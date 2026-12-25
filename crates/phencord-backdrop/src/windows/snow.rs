//! Snow in front of the wallpaper. A timer moves the flakes in the bitmap that
//! `WM_PAINT` shows, and only the small parts around them go to the window
//! again. It snows only while Discord is in front.

use std::{
   cell::RefCell,
   ffi::c_void,
   ptr,
   time::{
      Duration,
      Instant,
   },
};

use super::{
   LOCAL,
   win32::{
      BitBlt,
      Bitmap,
      CreateCompatibleDC,
      DeleteDC,
      GdiFlush,
      GetCurrentProcessId,
      GetDC,
      GetForegroundWindow,
      GetObjectW,
      GetWindowThreadProcessId,
      KillTimer,
      ReleaseDC,
      SRCCOPY,
      SelectObject,
      SetTimer,
      SystemParametersInfoW,
      window_dpi,
   },
};
use crate::snow::Painted;

pub(super) const TIMER_ID: usize = 2;
/// The system rounds this to its own clock, about 60 times a second.
const TIMER_MS: u32 = 15;
/// After a longer gap the flakes go on where they were.
const LONGEST_STEP: Duration = Duration::from_millis(100);

struct Snow {
   painted: Painted,
   /// Seconds it has been snowing.
   time:    f64,
   /// The last step, `None` while the flakes stand still.
   last:    Option<Instant>,
}

thread_local! {
   static SNOW: RefCell<Snow> = RefCell::new(Snow {
      painted: Painted::default(),
      time:    0.0,
      last:    None,
   });
}

/// "Animation effects" in the system's settings, from any thread.
pub(crate) fn prefers_less_motion() -> bool {
   const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
   let mut animates = 1i32;
   // SAFETY: Windows writes one `BOOL`.
   let known = unsafe {
      SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut animates).cast(), 0)
   };
   known != 0 && animates == 0
}

/// The bitmap is a new one, without snow in it.
pub(super) fn forget_picture() {
   SNOW.with_borrow_mut(|snow| snow.painted.forget());
}

/// Lets it snow when it is wanted, or stops it.
///
/// # Safety
/// On the backdrop's thread for its live `hwnd`, without a borrow of `LOCAL`.
pub(super) unsafe fn follow(hwnd: *mut c_void, is_wanted: bool) {
   let is_shown = LOCAL.with_borrow(|local| local.visible && !local.bitmap.is_null());
   let falls = is_wanted && is_shown && is_discord_in_front();
   let fell = SNOW.with_borrow_mut(|snow| {
      let fell = snow.last.is_some();
      if fell != falls {
         snow.last = falls.then(Instant::now);
      }
      fell
   });
   // SAFETY: `hwnd` belongs to this thread.
   unsafe {
      if falls && !fell {
         SetTimer(hwnd, TIMER_ID, TIMER_MS, ptr::null());
      } else if fell && !falls {
         KillTimer(hwnd, TIMER_ID);
      }
   }
}

pub(crate) fn is_discord_in_front() -> bool {
   let mut process = 0;
   // SAFETY: no preconditions, a null window leaves `process` as it is.
   unsafe {
      GetWindowThreadProcessId(GetForegroundWindow(), &mut process);
      process == GetCurrentProcessId()
   }
}

/// Moves the flakes and shows what changed.
///
/// # Safety
/// On the backdrop's thread for its live `hwnd`, without a borrow of `LOCAL`.
pub(super) unsafe fn step(hwnd: *mut c_void) {
   if !is_discord_in_front() {
      // SAFETY: the caller's promise.
      unsafe { follow(hwnd, false) };
      return;
   }
   let (bitmap, width, height, has_window_size) = LOCAL.with_borrow(|local| {
      (
         local.bitmap,
         local.bmp_w as usize,
         local.bmp_h as usize,
         local.bmp_w == local.target_w && local.bmp_h == local.target_h,
      )
   });
   // The picture for a window that is wider than 3840 pixels is a smaller one,
   // and Windows stretches it. A part of it would not fit in there.
   if bitmap.is_null() || !has_window_size {
      return;
   }
   let mut info = Bitmap::default();
   // SAFETY: `bitmap` is ours, and Windows fills in no more than the size says.
   let known = unsafe {
      GetObjectW(
         bitmap,
         std::mem::size_of::<Bitmap>() as i32,
         (&raw mut info).cast(),
      )
   };
   if known == 0
      || info.bits.is_null()
      || info.bits_per_pixel != 32
      || (info.width as usize, info.height as usize) != (width, height)
   {
      return;
   }
   // SAFETY: a 32 bit DIB section has `width * height * 4` bytes at `bits` as
   // long as `bitmap` lives, and only this thread knows it. It is in no device
   // context now, and `GdiFlush` has finished what was to be drawn.
   let picture = unsafe {
      GdiFlush();
      std::slice::from_raw_parts_mut(info.bits.cast::<u8>(), width * height * 4)
   };
   // SAFETY: `hwnd` is live.
   let scale = unsafe { window_dpi(hwnd) } as f32 / 96.0;
   let dirty = SNOW.with_borrow_mut(|snow| {
      let now = Instant::now();
      if let Some(last) = snow.last.replace(now) {
         snow.time += (now - last).min(LONGEST_STEP).as_secs_f64();
      }
      snow.painted.fall(picture, width, snow.time, scale).to_vec()
   });
   // SAFETY: the window and the bitmap are ours, both contexts are given back.
   unsafe {
      let window = GetDC(hwnd);
      if window.is_null() {
         return;
      }
      let memory = CreateCompatibleDC(window);
      if !memory.is_null() {
         let old = SelectObject(memory, bitmap);
         for area in dirty {
            let (x, y) = (area.left as i32, area.top as i32);
            let (w, h) = (area.right as i32 - x, area.bottom as i32 - y);
            let _ = BitBlt(window, x, y, w, h, memory, x, y, SRCCOPY);
         }
         SelectObject(memory, old);
         DeleteDC(memory);
      }
      ReleaseDC(hwnd, window);
   }
}
