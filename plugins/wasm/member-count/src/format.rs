//! Formatting and stylesheet builders for `MemberCount`.

#![forbid(unsafe_code)]

/// Digits up to 99,999, larger numbers rounded down to fit above the member
/// list: `123K`, `1.2M`.
pub(crate) fn short(n: u64) -> String {
   match n {
      0..=999 => n.to_string(),
      1_000..=99_999 => format!("{},{:03}", n / 1_000, n % 1_000),
      100_000..=999_999 => format!("{}K", n / 1_000),
      _ => format!("{}.{}M", n / 1_000_000, n % 1_000_000 / 100_000),
   }
}

/// Formats online/total/voice guild counts for the settings panel.
pub fn format_member_count_summary(
   online: Option<u64>,
   total: u64,
   in_voice: Option<u64>,
   show_voice: bool,
) -> String {
   fn format_thousands(n: u64) -> String {
      let digits = n.to_string();
      let mut out = String::with_capacity(digits.len() + digits.len() / 3);
      for (idx, ch) in digits.chars().enumerate() {
         let rem = digits.len() - idx;
         if idx > 0 && rem.is_multiple_of(3) {
            out.push(',');
         }
         out.push(ch);
      }
      out
   }

   let mut parts: Vec<String> = online
      .map(|online| format!("{} Online", format_thousands(online)))
      .into_iter()
      .collect();
   parts.push(format!("{} Members", format_thousands(total)));
   if show_voice {
      if let Some(v) = in_voice {
         parts.push(format!("{} In Voice", format_thousands(v)));
      }
   }
   parts.join(" \u{2022} ")
}
