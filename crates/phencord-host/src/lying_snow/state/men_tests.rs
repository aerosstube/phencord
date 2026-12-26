//! The snowman in the state of the snow: when he has to be drawn, whom he takes
//! a click away from, and what happens to the snow under him.

use super::{
   super::super::{
      SnowStretches,
      geom::SnowStretches as Stretches,
      snowman::Part,
      state::MouseMoveInput,
   },
   *,
};

const ON: SnowSettings = SnowSettings {
   lying:       true,
   falling:     false,
   less_motion: false,
};
const MAN: u64 = 2;
const PILE: u64 = 1;
const WINDOW: usize = 0x1;
/// The message box, and the picture of the man on it.
const BAR: [f32; 4] = [100.0, 482.0, 800.0, 33.0];
const BOX: [f32; 4] = [839.0, 434.0, 46.0, 63.0];
const FRAME: Duration = Duration::from_micros(16_667);

struct Room {
   store: SnowStore,
   now:   Instant,
}

fn point(x: f32, y: f32) -> [f32; 2] {
   // As he sees it: he stands in the middle of the picture.
   [BOX[0] + BOX[2] / 2.0 + x, BOX[1] + FOOT + y]
}

impl Room {
   fn new(settings: SnowSettings) -> Self {
      let mut room = Self {
         store: SnowStore::new(),
         now:   Instant::now(),
      };
      room.draw(settings);
      room
   }

   fn draw(&mut self, settings: SnowSettings) -> Option<ManPlan> {
      let _ = self
         .store
         .prepare_frame(PILE, None, 18.0, self.now, settings, true);
      let (plan, _) = self
         .store
         .prepare_man(MAN, Some(PILE), self.now, settings, true);
      plan
   }

   fn input(&self, pos: [f32; 2], phase: u8) -> ManInput {
      let on_him = point_in_rect(pos, BOX);
      ManInput {
         key: MAN,
         window: WINDOW,
         phase,
         pos,
         bounds: BOX,
         is_hovered: on_him,
         settings_open: false,
      }
   }

   /// Both hear every move, as in Discord.
   fn mouse(&mut self, pos: [f32; 2]) -> TickOutcome {
      self.now += Duration::from_millis(16);
      let snow = |phase| {
         MouseMoveInput {
            key: PILE,
            window: WINDOW,
            phase,
            pos,
            bounds: BAR,
            content_mask: [0.0, 0.0, 2000.0, 2000.0],
            edge_pts: 18.0,
            edge_ratio: 18.0 / 33.0,
            is_hovered: true,
            settings_open: false,
         }
      };
      // Whoever is asked last answers for both of them.
      let mut out = None;
      for phase in [0, 1] {
         let _ = self.store.on_mouse_move(snow(phase), self.now, ON, true);
         let man = self.input(pos, phase);
         out = Some(self.store.on_mouse_near_man(man, self.now, ON, true));
      }
      out.expect("both phases")
   }

   /// Follows the timers until nothing is planned, no longer than `most`. How
   /// many pictures that were.
   fn run(&mut self, most: Duration) -> usize {
      let (mut pictures, end) = (0, self.now + most);
      let mut timer = self.store.plan_timer(self.now, true);
      if timer == TimerAction::Keep {
         let left = self.store.scheduled_wake;
         timer = left.map_or(timer, |at| TimerAction::Schedule(at - self.now));
      }
      while let TimerAction::Schedule(pause) = timer {
         if self.now + pause > end {
            break;
         }
         self.now += pause;
         let out = self.store.on_timer(self.now, ON, true);
         pictures += usize::from(out.repaint);
         timer = out.timer;
      }
      pictures
   }

   fn shapes(&mut self) -> Vec<Shape> {
      self.draw(ON).expect("he moves").shapes
   }
}

fn has(shapes: &[Shape], wanted: Part) -> bool {
   let is_it = |shape: &Shape| matches!(shape, Shape::Picture { part, .. } if *part == wanted);
   shapes.iter().any(is_it)
}

#[test]
fn he_moves_only_with_lying_snow_and_when_motion_is_wanted() {
   for (settings, moves) in [
      (ON, true),
      (
         SnowSettings {
            falling: true,
            ..ON
         },
         true,
      ),
      (SnowSettings { lying: false, ..ON }, false),
      (
         SnowSettings {
            less_motion: true,
            ..ON
         },
         false,
      ),
      (SnowSettings::OFF, false),
   ] {
      let mut room = Room::new(settings);
      assert_eq!(room.draw(settings).is_some(), moves, "{settings:?}");
   }
}

#[test]
fn he_costs_nothing_while_nobody_is_near() {
   let mut room = Room::new(ON);
   assert_eq!(room.run(Duration::from_secs(600)), 0);
   // The mouse goes around far away.
   for i in 0..200 {
      let out = room.mouse([200.0 + i as f32, 100.0]);
      assert!(!out.repaint, "{i}");
   }
   assert_eq!(room.run(Duration::from_secs(600)), 0);
}

#[test]
fn he_turns_his_head_thirty_times_a_second_at_most() {
   let mut room = Room::new(ON);
   room.mouse(point(-140.0, -100.0));
   let before = room.shapes();
   let pictures = room.run(Duration::from_secs(1));
   assert!((3..=31).contains(&pictures), "{pictures}");
   assert_ne!(room.shapes(), before);
   assert_eq!(room.run(Duration::from_secs(600)), 0, "he is done");
   // The mouse leaves the window, and he looks ahead again.
   let now = room.now;
   room.store.on_mouse_exit(WINDOW, now);
   assert!(room.run(Duration::from_secs(1)) > 2);
   assert_eq!(room.shapes(), Snowman::new().shapes());
}

#[test]
fn a_click_on_him_is_his_and_no_other_one() {
   let mut room = Room::new(ON);
   let (now, on_him, beside) = (room.now, point(0.0, -10.0), point(-20.0, -55.0));
   let mut click = |change: &dyn Fn(&mut ManInput), settings: SnowSettings| {
      let mut input = Room::new(ON).input(on_him, 1);
      change(&mut input);
      let (is_his, out) = room.store.on_man_clicked(input, now, settings, true);
      assert_eq!(
         is_his,
         out.repaint || out.timer != TimerAction::Keep,
         "{input:?}"
      );
      is_his
   };
   assert!(!click(&|input| input.pos = beside, ON));
   assert!(
      !click(&|input| input.is_hovered = false, ON),
      "a menu is over him"
   );
   assert!(!click(&|input| input.settings_open = true, ON));
   assert!(!click(&|input| input.key = 77, ON));
   assert!(!click(&|input| input.bounds[3] = 0.0, ON));
   assert!(!click(&|input| input.pos[0] = f32::NAN, ON));
   assert!(click(&|_| {}, ON));
   let pictures = room.run(Duration::from_secs(600));
   assert!((20..120).contains(&pictures), "{pictures}");
   assert_eq!(room.shapes(), Snowman::new().shapes());
}

#[test]
fn the_mouse_shows_that_he_can_be_clicked() {
   let mut room = Room::new(ON);
   assert!(!room.draw(ON).unwrap().is_under_mouse);
   assert!(room.mouse(point(0.0, -10.0)).repaint);
   assert!(room.draw(ON).unwrap().is_under_mouse);
   let mut input = room.input(point(1.0, -10.0), 1);
   input.is_hovered = false;
   let now = room.now;
   assert!(room.store.on_mouse_near_man(input, now, ON, true).repaint);
   assert!(
      !room.draw(ON).unwrap().is_under_mouse,
      "something covers him"
   );
}

#[test]
fn a_swing_knocks_him_over_and_he_comes_back() {
   let mut room = Room::new(ON);
   room.mouse(point(-90.0, -20.0));
   assert!(has(&room.shapes(), Part::Body));
   assert!(room.mouse(point(30.0, -20.0)).repaint);
   let plan = room.draw(ON).unwrap();
   assert!(!has(&plan.shapes, Part::Body) && has(&plan.shapes, Part::Hat));
   assert!(plan.grains.len() > 40);
   let now = room.now;
   room.store.on_mouse_exit(WINDOW, now);
   // Everything falls, then nothing happens for a while, and then he comes.
   assert!(room.run(Duration::from_millis(1600)) > 30);
   let quiet = room.run(Duration::from_secs(1));
   assert!(quiet < 3, "{quiet}");
   assert!(!has(&room.shapes(), Part::Body));
   assert!(room.run(Duration::from_secs(600)) > 60);
   assert_eq!(room.shapes(), Snowman::new().shapes());
   assert_eq!(room.run(Duration::from_secs(600)), 0);
}

#[test]
fn he_stands_on_firm_snow() {
   let mut room = Room::new(ON);
   let edge = BAR[1] + 18.0;
   // The first move tells where both of them are.
   room.mouse([500.0, edge - 4.0]);
   for i in 0..60 {
      room.mouse([500.0 + 6.0 * i as f32, edge - 4.0]);
   }
   let now = room.now;
   let (plan, _) = room.store.prepare_frame(PILE, None, 18.0, now, ON, true);
   let depth_at = |stretches: &SnowStretches, x: f32| {
      match stretches {
         Stretches::Clipped { stretches, .. } => {
            let here = stretches.iter().find(|s| (s.from..s.to).contains(&x));
            here.map_or(0.0, |s| s.depth)
         },
         other => panic!("{other:?}"),
      }
   };
   let stretches = plan.unwrap().stretches;
   let man = BOX[0] + BOX[2] / 2.0 - BAR[0];
   assert!(
      depth_at(&stretches, man) > 0.7,
      "{}",
      depth_at(&stretches, man)
   );
   assert!(depth_at(&stretches, man - 60.0) < 0.2);
   assert!(room.store.men[&MAN].man.stands());
}

#[test]
fn he_comes_with_the_snow() {
   let falling = SnowSettings {
      falling: true,
      ..ON
   };
   let mut room = Room::new(falling);
   assert_eq!(
      room.draw(falling).unwrap().shapes,
      [],
      "there is no snow yet"
   );
   let mut came = None;
   for i in 0..1200 {
      room.now += FRAME;
      let now = room.now;
      room.store.on_timer(now, falling, true);
      if came.is_none() && has(&room.draw(falling).unwrap().shapes, Part::Hat) {
         came = Some(i);
      }
   }
   let came = came.expect("he comes") as f32 / 60.0;
   assert!((5.0..8.0).contains(&came), "{came}");
   // In a window that opens later he is there at once.
   let now = room.now;
   let (late, _) = room.store.prepare_man(9, Some(8), now, falling, true);
   assert!(has(&late.unwrap().shapes, Part::Hat));
}

#[test]
fn there_are_not_more_of_them_than_message_boxes() {
   let mut store = SnowStore::new();
   let t0 = Instant::now();
   for key in 0..100 {
      let now = t0 + Duration::from_millis(key);
      assert!(store.prepare_man(key, None, now, ON, true).0.is_some());
   }
   assert_eq!(store.men.len(), MOST_MEN);
   assert!(store.men.contains_key(&99) && !store.men.contains_key(&0));
}
