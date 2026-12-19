//! Diffs per-plugin JSON settings snapshots into typed [`SettingValue`]
//! updates.

#![forbid(unsafe_code)]

use std::collections::BTreeSet;

use phencord_common::PhencordConfig;
use phencord_sdk::types::{
   SettingDef,
   SettingKind,
   SettingValue,
};
use serde_json::Value;

fn json_to_setting_value(val: &Value) -> Option<SettingValue> {
   match val {
      Value::Bool(b) => Some(SettingValue::Bool(*b)),
      Value::String(s) => Some(SettingValue::String(s.clone())),
      Value::Number(n) => {
         n.as_f64()
            .filter(|v| v.is_finite())
            .map(SettingValue::Number)
      },
      _ => None,
   }
}

fn default_setting_value(def: &SettingDef) -> SettingValue {
   match &def.kind {
      SettingKind::Bool(b) => SettingValue::Bool(*b),
      SettingKind::String(spec) => SettingValue::String(spec.default_val.clone()),
      SettingKind::Select(spec) => SettingValue::String(spec.default_val.clone()),
      SettingKind::Number(range) => SettingValue::Number(range.default_val),
   }
}

/// Computes `(key, next_value)` pairs for settings of `plugin_id` that changed
/// between `prev` and `next`, mapping removed keys back to their manifest
/// defaults.
pub(crate) fn diff_plugin_settings(
   prev: &PhencordConfig,
   next: &PhencordConfig,
   plugin_id: &str,
   defs: &[SettingDef],
) -> Vec<(String, SettingValue)> {
   let prev_map = prev.plugin_settings.get(plugin_id);
   let next_map = next.plugin_settings.get(plugin_id);
   if prev_map == next_map {
      return Vec::new();
   }

   let mut keys: BTreeSet<&str> = BTreeSet::new();
   if let Some(m) = prev_map {
      keys.extend(m.keys().map(String::as_str));
   }
   if let Some(m) = next_map {
      keys.extend(m.keys().map(String::as_str));
   }
   for def in defs {
      keys.insert(def.key.as_str());
   }

   let mut changed = Vec::new();
   for key in keys {
      let old_val = prev_map.and_then(|m| m.get(key));
      let new_val = next_map.and_then(|m| m.get(key));
      if old_val == new_val {
         continue;
      }
      let converted = match new_val {
         Some(v) => json_to_setting_value(v),
         None => {
            defs
               .iter()
               .find(|d| d.key == key)
               .map(default_setting_value)
         },
      };
      if let Some(sv) = converted {
         changed.push((key.to_owned(), sv));
      }
   }
   changed
}
