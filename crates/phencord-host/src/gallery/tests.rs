use super::*;

/// A folder that is gone after the test.
struct Folder(PathBuf);

impl Folder {
   fn new(name: &str) -> Self {
      let path = std::env::temp_dir().join(format!("phencord-{name}-{}", std::process::id()));
      let _ = fs::remove_dir_all(&path);
      fs::create_dir_all(&path).expect("folder");
      Self(path)
   }
}

impl Drop for Folder {
   fn drop(&mut self) {
      let _ = fs::remove_dir_all(&self.0);
   }
}

#[test]
fn a_name_that_is_taken_gets_a_number() {
   let folder = Folder::new("free-name");
   assert_eq!(free_name(&folder.0, "sea.theme.css"), "sea.theme.css");
   fs::write(folder.0.join("sea.theme.css"), "").expect("file");
   assert_eq!(free_name(&folder.0, "sea.theme.css"), "sea-2.theme.css");
   // A theme of the user never hides one of Phencord.
   assert_eq!(
      free_name(&folder.0, "blue-hour.theme.css"),
      "blue-hour-2.theme.css"
   );
}
