//! Component compilation, static import audit, instantiation, manifest
//! verification, and guarded calls.

#![forbid(unsafe_code)]

use std::sync::{
   Arc,
   atomic::AtomicU64,
};

use phencord_sdk::types::{
   GatewayEvent,
   PluginManifest,
   SettingValue,
   UiActionEvent,
   Verdict,
   VoiceDecision,
   VoiceEvent,
};
use wasmtime::{
   Engine,
   Store,
   component::{
      Component,
      HasSelf,
      Linker,
   },
};

use crate::{
   backend::HostBackend,
   bindings::Plugin,
   convert::{
      gateway_event_to_wit,
      manifest_from_wit,
      setting_value_to_wit,
      ui_action_to_wit,
      verdict_from_wit,
      voice_decision_from_wit,
      voice_event_to_wit,
   },
   engine::{
      EngineRuntime,
      EpochWatchdog,
   },
   limits::{
      BUDGET_EVENT,
      BUDGET_HOT_VOICE,
      BUDGET_LIFECYCLE,
      BUDGET_MANIFEST,
      CallBudget,
      HOSTCALL_FUEL_BYTES,
      MAX_COMPONENT_HANDLES,
   },
   manifest::{
      GrantSet,
      HostInitError,
      cross_check_manifests,
      is_allowed_import,
   },
   store_state::PluginStoreState,
};

/// Live instantiated WASM component bound to its isolated [`Store`].
pub(crate) struct ActiveInstance {
   store:    Store<PluginStoreState>,
   bindings: Plugin,
}

fn fmt_wt_err(err: wasmtime::Error) -> String {
   format!("{err:#}")
}

/// Compiles portable component bytes for Pulley64 and enforces the strict
/// import allowlist.
pub(crate) fn compile_and_audit(
   engine: &Engine,
   wasm_bytes: &[u8],
) -> Result<Arc<Component>, HostInitError> {
   let component = Component::from_binary(engine, wasm_bytes)
      .map_err(|e| HostInitError::Compile(fmt_wt_err(e)))?;

   for (import_name, _) in component.component_type().imports(engine) {
      if !is_allowed_import(import_name) {
         return Err(HostInitError::DisallowedImport(import_name.to_owned()));
      }
   }

   Ok(Arc::new(component))
}

pub(crate) fn new_verification_store(
   engine: &Engine,
   plugin_id: String,
   backend: Arc<dyn HostBackend>,
   permission_denials: Arc<AtomicU64>,
   state_revision: Arc<AtomicU64>,
) -> Store<PluginStoreState> {
   let mut state =
      PluginStoreState::new(plugin_id, GrantSet::EMPTY, backend, permission_denials);
   state.state_revision = state_revision;
   let mut store = Store::new(engine, state);
   store.limiter(|s| &mut s.limits);
   store.epoch_deadline_trap();
   store.set_hostcall_fuel(HOSTCALL_FUEL_BYTES);
   store.set_max_component_handles(MAX_COMPONENT_HANDLES);
   store
}

pub(crate) fn promote_verified_grants(store: &mut Store<PluginStoreState>, grants: GrantSet) {
   let data = store.data_mut();
   data.grants = grants;
   data.revoke_on_drop = true;
}

/// Instantiates `component`, cross-checks `export manifest()`, and executes
/// `export enable()`.
///
/// Instantiation (`start`) and `manifest()` run strictly with
/// [`GrantSet::EMPTY`]; capability grants and `revoke_on_drop` are enabled only
/// after `cross_check_manifests` succeeds.
///
/// On error, returns `(error, trip_immediately)` so the host immediately trips
/// the circuit breaker on traps or manifest mismatches while keeping logical
/// guest `Err(msg)` failures recoverable.
pub(crate) fn instantiate_and_verify(
   runtime: &EngineRuntime,
   component: &Component,
   section_manifest: &PluginManifest,
   grants: GrantSet,
   backend: Arc<dyn HostBackend>,
   permission_denials: Arc<AtomicU64>,
   state_revision: Arc<AtomicU64>,
) -> Result<ActiveInstance, (HostInitError, bool)> {
   let mut store = new_verification_store(
      &runtime.engine,
      section_manifest.id.clone(),
      backend,
      permission_denials,
      state_revision,
   );

   let mut linker: Linker<PluginStoreState> = Linker::new(&runtime.engine);
   Plugin::add_to_linker::<_, HasSelf<_>>(&mut linker, |s| s)
      .map_err(|e| (HostInitError::Instantiate(fmt_wt_err(e)), false))?;

   // Guard instantiation itself so a malicious core `start` function cannot
   // spin forever.
   if let Err(e) = arm_call(&mut store, BUDGET_LIFECYCLE) {
      return Err((HostInitError::Instantiate(fmt_wt_err(e)), false));
   }
   let bindings = {
      let _in_flight = runtime.watchdog.enter();
      Plugin::instantiate(&mut store, component, &linker)
   }
   .map_err(|e| {
      (
         HostInitError::Trap(format!("instantiate failed: {e:#}")),
         true,
      )
   })?;

   // Cross-check runtime manifest() against the discovery custom section before
   // granting anything.
   if let Err(e) = arm_call(&mut store, BUDGET_MANIFEST) {
      return Err((HostInitError::Instantiate(fmt_wt_err(e)), false));
   }
   let wit_manifest = {
      let _in_flight = runtime.watchdog.enter();
      bindings.call_manifest(&mut store)
   }
   .map_err(|e| {
      (
         HostInitError::Trap(format!("manifest() trapped: {e:#}")),
         true,
      )
   })?;

   let runtime_manifest = manifest_from_wit(wit_manifest);
   if let Err(err) = cross_check_manifests(section_manifest, &runtime_manifest) {
      return Err((err, true));
   }

   // Promote declared grants and arm drop-time revocation only after manifest
   // verification passes.
   promote_verified_grants(&mut store, grants);
   if let Err(e) = arm_call(&mut store, BUDGET_LIFECYCLE) {
      store.data_mut().cleanup_resources();
      return Err((HostInitError::Instantiate(fmt_wt_err(e)), false));
   }
   let enable_result = {
      let _in_flight = runtime.watchdog.enter();
      bindings.call_enable(&mut store)
   };
   match enable_result {
      Ok(Ok(())) => Ok(ActiveInstance { store, bindings }),
      Ok(Err(msg)) => {
         store.data_mut().cleanup_resources();
         Err((HostInitError::EnableFailed(msg), false))
      },
      Err(trap) => {
         store.data_mut().cleanup_resources();
         Err((
            HostInitError::Trap(format!("enable() trapped: {trap:#}")),
            true,
         ))
      },
   }
}

fn arm_call(store: &mut Store<PluginStoreState>, budget: CallBudget) -> wasmtime::Result<()> {
   store.set_fuel(budget.fuel)?;
   store.set_epoch_deadline(budget.epoch_ticks);
   Ok(())
}

impl ActiveInstance {
   /// Invokes `disable()` under lifecycle budget and revokes all registered
   /// host resources.
   pub fn shutdown(mut self, watchdog: &EpochWatchdog) {
      if arm_call(&mut self.store, BUDGET_LIFECYCLE).is_ok() {
         let _in_flight = watchdog.enter();
         if let Err(err) = self.bindings.call_disable(&mut self.store) {
            log::warn!(
               "wasm plugin `{}` disable() trapped: {err:#}",
               self.store.data().plugin_id
            );
         }
      }
      self.store.data_mut().cleanup_resources();
   }

   /// Forcefully revokes resources before dropping a poisoned instance after a
   /// trap.
   pub fn cleanup_after_trap(mut self) {
      self.store.data_mut().cleanup_resources();
   }

   pub fn call_on_setting_changed(
      &mut self,
      watchdog: &EpochWatchdog,
      key: &str,
      value: &SettingValue,
   ) -> Result<(), String> {
      arm_call(&mut self.store, BUDGET_LIFECYCLE).map_err(fmt_wt_err)?;
      let wit_val = setting_value_to_wit(value);
      let _in_flight = watchdog.enter();
      self
         .bindings
         .call_on_setting_changed(&mut self.store, key, &wit_val)
         .map_err(fmt_wt_err)
   }

   pub fn call_on_gateway_event(
      &mut self,
      watchdog: &EpochWatchdog,
      event: &GatewayEvent,
   ) -> Result<(), String> {
      arm_call(&mut self.store, BUDGET_EVENT).map_err(fmt_wt_err)?;
      let wit_event = gateway_event_to_wit(event);
      let _in_flight = watchdog.enter();
      self
         .bindings
         .call_on_gateway_event(&mut self.store, &wit_event)
         .map_err(fmt_wt_err)
   }

   pub fn call_on_outgoing_message(
      &mut self,
      watchdog: &EpochWatchdog,
      payload_json: &str,
   ) -> Result<Verdict, String> {
      arm_call(&mut self.store, BUDGET_EVENT).map_err(fmt_wt_err)?;
      let _in_flight = watchdog.enter();
      self
         .bindings
         .call_on_outgoing_message(&mut self.store, payload_json)
         .map(verdict_from_wit)
         .map_err(fmt_wt_err)
   }

   pub fn call_on_edit_message(
      &mut self,
      watchdog: &EpochWatchdog,
      content: &str,
   ) -> Result<Verdict, String> {
      arm_call(&mut self.store, BUDGET_EVENT).map_err(fmt_wt_err)?;
      let _in_flight = watchdog.enter();
      self
         .bindings
         .call_on_edit_message(&mut self.store, content)
         .map(verdict_from_wit)
         .map_err(fmt_wt_err)
   }

   pub fn call_on_incoming_message(
      &mut self,
      watchdog: &EpochWatchdog,
      payload_json: &str,
   ) -> Result<Verdict, String> {
      arm_call(&mut self.store, BUDGET_EVENT).map_err(fmt_wt_err)?;
      let _in_flight = watchdog.enter();
      self
         .bindings
         .call_on_incoming_message(&mut self.store, payload_json)
         .map(verdict_from_wit)
         .map_err(fmt_wt_err)
   }

   pub fn call_on_voice_event(
      &mut self,
      watchdog: &EpochWatchdog,
      event: &VoiceEvent,
   ) -> Result<VoiceDecision, String> {
      arm_call(&mut self.store, BUDGET_HOT_VOICE).map_err(fmt_wt_err)?;
      let wit_event = voice_event_to_wit(event);
      let _in_flight = watchdog.enter();
      self
         .bindings
         .call_on_voice_event(&mut self.store, &wit_event)
         .map(voice_decision_from_wit)
         .map_err(fmt_wt_err)
   }

   pub fn call_on_ui_action(
      &mut self,
      watchdog: &EpochWatchdog,
      action: &UiActionEvent,
   ) -> Result<(), String> {
      arm_call(&mut self.store, BUDGET_EVENT).map_err(fmt_wt_err)?;
      let wit_action = ui_action_to_wit(action);
      let _in_flight = watchdog.enter();
      self
         .bindings
         .call_on_ui_action(&mut self.store, &wit_action)
         .map_err(fmt_wt_err)
   }

   pub fn call_on_tick(&mut self, watchdog: &EpochWatchdog, now_ms: u64) -> Result<(), String> {
      arm_call(&mut self.store, BUDGET_EVENT).map_err(fmt_wt_err)?;
      let _in_flight = watchdog.enter();
      self
         .bindings
         .call_on_tick(&mut self.store, now_ms)
         .map_err(fmt_wt_err)
   }
}
