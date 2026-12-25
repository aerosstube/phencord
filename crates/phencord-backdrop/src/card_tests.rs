use super::*;

fn look() -> CardLook {
   CardLook {
      window:  [7, 13, 24],
      chat:    [11, 20, 34],
      message: [17, 29, 47],
      strong:  [240, 245, 252],
      text:    [204, 216, 232],
      muted:   [143, 162, 187],
      accent:  [255, 178, 122],
      link:    [141, 195, 255],
      cover:   0.5,
      dim:     0.05,
   }
}

#[test]
#[ignore = "writes a picture to look at"]
fn picture_to_look_at() {
   let dir = std::path::PathBuf::from(std::env::var("CARD_DIR").unwrap());
   let picture = crate::picture::load_picture(&dir.join("blue-hour.webp")).unwrap();
   std::fs::write(
      dir.join("card.png"),
      draw_card(&look(), Some(&picture)).unwrap(),
   )
   .unwrap();
   std::fs::write(
      dir.join("card-plain.png"),
      draw_card(&look(), None).unwrap(),
   )
   .unwrap();
}
