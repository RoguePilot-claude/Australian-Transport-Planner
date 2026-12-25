//! The Android app's screens (rust/android/ui/app.slint), built for the computer so the tests
//! below can tap them with Slint's testing backend. Run with `cargo test -p trainplanner-ui-test`
//! (plain `cargo test` in rust/ runs it too, and so does the release workflow).
slint::include_modules!();

#[cfg(test)]
mod keyboard {
    //! Every text box keeps the keyboard once tapped, in every look, and Back still works.
    //!
    //! The app's back button only reaches the app while something has the focus, so a 400 ms
    //! timer in app.slint hands the focus back to the back-button scope whenever no text box
    //! has it. Each time a text box was added without telling that timer, the timer took the
    //! focus straight back and the keyboard closed. These tests tap every box and check it
    //! still has the keyboard a couple of seconds later, and they fail when app.slint has a
    //! text box on a screen they don't visit.

    use super::*;
    use i_slint_backend_testing::{ElementHandle, ElementQuery};
    use slint::platform::{Key, PointerEventButton, WindowEvent};
    use slint::{ComponentHandle, VecModel};
    use std::rc::Rc;
    use std::time::Duration;

    const STATION: &str = "Type a station or stop";
    /// The time boxes: a tap opens the clock dial rather than the keyboard.
    const TIME: &str = "HH:MM";

    /// A screen with text boxes: its name, how to get there, and the boxes on it, by their
    /// placeholder text.
    struct Screen {
        name: &'static str,
        open: fn(&AppWindow),
        boxes: &'static [&'static str],
        /// Shown over a tab, whose own boxes are covered and so not tapped here.
        over: bool,
    }

    const SCREENS: &[Screen] = &[
        Screen {
            name: "Plan",
            open: |a| a.set_tab(0),
            boxes: &[STATION, STATION, TIME],
            over: false,
        },
        Screen {
            name: "Explore",
            open: |a| a.set_tab(1),
            boxes: &["Search stops or places"],
            over: false,
        },
        Screen {
            name: "Settings, with the API key box open",
            open: |a| {
                a.set_tab(3);
                a.set_key_editing(true);
            },
            boxes: &["API key", STATION, STATION],
            over: false,
        },
        Screen {
            name: "First open (home and work)",
            open: |a| {
                a.set_tab(4);
                a.set_ask_home(true);
            },
            boxes: &[STATION, STATION],
            over: true,
        },
    ];

    /// Every look in Settings > Look (each picks one of the layouts), counted from the Look
    /// choices in app.slint so a new look is tested without adding it here.
    pub(crate) fn looks() -> std::ops::Range<i32> {
        let src = include_str!("../../android/ui/app.slint");
        let at = src.find("title: \"Look\";").expect("the Look setting in app.slint");
        let line = src[at..].lines().find(|l| l.trim_start().starts_with("choices:")).expect("the Look choices");
        let n = line.matches('"').count() / 2;
        assert!(n >= 9, "only {n} looks found in app.slint's Look choices");
        0..n as i32
    }

    /// Moves the clock on and runs what the event loop runs each turn on the phone: due
    /// timers and `changed` handlers.
    fn wait(ms: u64) {
        for _ in 0..ms / 50 {
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
            slint::platform::update_timers_and_animations();
        }
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(ms % 50));
        slint::platform::update_timers_and_animations();
    }

    fn key(app: &AppWindow, text: &str) {
        let text: slint::SharedString = text.into();
        app.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        app.window()
            .dispatch_event(WindowEvent::KeyReleased { text });
    }

    /// The phone's back button, as Slint's Android backend sends it.
    fn back(app: &AppWindow) {
        let text: slint::SharedString = Key::Back.into();
        key(app, &text);
    }

    fn app() -> AppWindow {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        // Tall enough that every box on a screen is in view without scrolling.
        app.window().set_size(slint::LogicalSize::new(420., 4000.));
        app.set_ready(true);
        app.set_favourites(
            Rc::new(VecModel::from(vec![FavRow {
                title: "Westall to Upfield".into(),
                tag: "Ride".into(),
            }]))
            .into(),
        );
        app.show().unwrap();
        app
    }

    /// Back to no screen-specific state, on the Trip tab, nothing typed in.
    fn reset(app: &AppWindow) {
        app.set_ask_home(false);
        app.set_key_editing(false);
        app.set_tab(0);
        wait(1000);
    }

    /// The text boxes now on screen, top to bottom: each LineEdit once (the testing backend
    /// can list the same element more than once).
    fn text_boxes(app: &AppWindow) -> Vec<ElementHandle> {
        let mut found: Vec<ElementHandle> = Vec::new();
        for e in ElementQuery::from_root(app)
            .match_descendants()
            .match_type_name("LineEdit")
            .find_all()
        {
            let (p, s) = (e.absolute_position(), e.size());
            if s.width <= 0. || s.height <= 0. || e.computed_opacity() <= 0. {
                continue;
            }
            if !found
                .iter()
                .any(|f| f.absolute_position() == p && f.size() == s)
            {
                found.push(e);
            }
        }
        found.sort_by(|a, b| a.absolute_position().y.total_cmp(&b.absolute_position().y));
        found
    }

    fn placeholder(e: &ElementHandle) -> String {
        e.accessible_placeholder_text()
            .map(|t| t.to_string())
            .unwrap_or_default()
    }

    #[test]
    fn every_text_box_keeps_the_keyboard() {
        let app = app();
        let mut problems = Vec::new();
        for look in looks() {
            app.set_look(look);
            for screen in SCREENS {
                reset(&app);
                (screen.open)(&app);
                wait(1000);
                let boxes = text_boxes(&app);
                let names: Vec<String> = boxes.iter().map(|b| placeholder(b)).collect();
                for want in screen.boxes {
                    let have = names.iter().filter(|n| n == want).count();
                    let need = screen.boxes.iter().filter(|n| n == &want).count();
                    if have < need {
                        problems.push(format!("look {look}, {}: expected {need} box(es) \"{want}\", found {have} (found {names:?})", screen.name));
                    }
                }
                for (i, name) in names.iter().enumerate() {
                    if screen.over && !screen.boxes.contains(&name.as_str()) {
                        continue;
                    }
                    let what = format!("look {look}, {}: the \"{name}\" box", screen.name);
                    // Start from nothing typed in: the back-button scope has the focus. That
                    // makes the screen anew, so the boxes are looked up again.
                    reset_focus(&app);
                    let Some(b) = text_boxes(&app).into_iter().nth(i) else {
                        problems.push(format!("{what} went away"));
                        continue;
                    };
                    b.mock_single_click(PointerEventButton::Left);
                    wait(50);
                    if !app.get_typing() {
                        if name != TIME {
                            problems.push(format!("{what} didn't take the keyboard when tapped"));
                        }
                        // Close the clock dial the time boxes open, as Back does.
                        app.invoke_go_back();
                        wait(500);
                        continue;
                    }
                    key(&app, "a");
                    // Five turns of the 400 ms timer.
                    wait(2000);
                    if !app.get_typing() {
                        problems.push(format!(
                            "{what} lost the keyboard within 2 seconds of being tapped"
                        ));
                        continue;
                    }
                    key(&app, "b");
                    wait(100);
                    if !app.get_typing() {
                        problems.push(format!("{what} lost the keyboard while typing"));
                    }
                }
            }
        }
        assert!(
            problems.is_empty(),
            "Text boxes that lose the keyboard:\n{}",
            problems.join("\n")
        );
    }

    /// Takes the keyboard away from any box: a new tab hands the focus to the back-button
    /// scope, as when someone moves between tabs.
    fn reset_focus(app: &AppWindow) {
        let tab = app.get_tab();
        app.set_tab(if tab == 0 { 1 } else { 0 });
        wait(100);
        app.set_tab(tab);
        wait(500);
        assert!(!app.get_typing(), "a new tab lets go of the keyboard");
    }

    #[test]
    fn back_works_with_and_without_the_keyboard() {
        let app = app();
        for look in looks() {
            app.set_look(look);
            reset(&app);
            // The home screen in the one-home-screen layout, the Trip tab in the others.
            let home = if app.get_layout() == 3 { 5 } else { 0 };
            // Nothing typed in: Back from Settings goes home.
            app.set_tab(3);
            wait(1000);
            assert!(!app.get_typing());
            back(&app);
            wait(100);
            assert_eq!(
                app.get_tab(),
                home,
                "look {look}: Back from Settings with no box tapped"
            );
            // Typing in a Settings box: Back still reaches the app.
            app.set_tab(3);
            app.set_key_editing(true);
            wait(1000);
            let key_box = text_boxes(&app)
                .into_iter()
                .find(|b| placeholder(b) == "API key")
                .expect("the API key box");
            key_box.mock_single_click(PointerEventButton::Left);
            wait(1000);
            assert!(
                app.get_typing(),
                "look {look}: the API key box has the keyboard"
            );
            // Back reaches the app: it closes the key box first, then leaves Settings.
            back(&app);
            wait(100);
            assert!(
                !app.get_key_editing() && app.get_tab() == 3,
                "look {look}: Back while typing in the API key box closes the box"
            );
            back(&app);
            wait(100);
            assert_eq!(
                app.get_tab(),
                home,
                "look {look}: Back from Settings after typing in the API key box"
            );
            // The keyboard was let go of with the tab, and Back works again within the timer's turn.
            wait(1000);
            app.set_tab(4);
            wait(1000);
            back(&app);
            wait(100);
            assert_eq!(
                app.get_tab(),
                home,
                "look {look}: Back from Pinned after typing"
            );
        }
    }

    #[test]
    fn back_from_the_trains_planned_goes_to_the_trip_form() {
        let app = app();
        let cleared = Rc::new(std::cell::Cell::new(0));
        {
            let (c, w) = (cleared.clone(), app.as_weak());
            app.on_clear_plan(move || {
                c.set(c.get() + 1);
                w.unwrap()
                    .set_results(Rc::new(VecModel::<OptionRow>::default()).into());
            });
        }
        for look in looks() {
            app.set_look(look);
            reset(&app);
            app.set_from_text("Westall".into());
            app.set_to_text("Upfield".into());
            app.set_results(Rc::new(VecModel::from(vec![OptionRow::default()])).into());
            wait(1000);
            let before = cleared.get();
            back(&app);
            wait(100);
            assert_eq!(app.get_tab(), 0, "look {look}: Back stays on the Trip tab");
            assert_eq!(cleared.get(), before + 1, "look {look}: Back takes the trains away");
            assert_eq!(
                (app.get_from_text().as_str(), app.get_to_text().as_str()),
                ("Westall", "Upfield"),
                "look {look}: From and To are kept"
            );
            // With no trains, Back from the Trip tab is Android's (or goes home).
            back(&app);
            wait(100);
            assert_eq!(cleared.get(), before + 1);
        }
    }

    #[test]
    fn a_picked_station_puts_the_cursor_at_the_end_of_its_name() {
        let app = app();
        reset(&app);
        let w = app.as_weak();
        app.on_from_picked(move |name| {
            let a = w.unwrap();
            a.set_from_text(name);
            a.set_from_matches(Rc::new(VecModel::<slint::SharedString>::default()).into());
        });
        let from = text_boxes(&app)
            .into_iter()
            .find(|b| placeholder(b) == STATION)
            .expect("the From box");
        from.mock_single_click(PointerEventButton::Left);
        wait(500);
        for k in ["F", "l", "i", "n"] {
            key(&app, k);
        }
        assert_eq!(app.get_from_text().as_str(), "Flin");
        app.set_from_matches(Rc::new(VecModel::from(vec![slint::SharedString::from("Flinders Street")])).into());
        wait(100);
        let row = ElementQuery::from_root(&app)
            .match_descendants()
            .match_accessible_label("Flinders Street")
            .find_first()
            .expect("the suggestion");
        row.mock_single_click(PointerEventButton::Left);
        wait(100);
        assert_eq!(app.get_from_text().as_str(), "Flinders Street");
        key(&app, " ");
        key(&app, "x");
        assert_eq!(app.get_from_text().as_str(), "Flinders Street x", "typing after a pick goes at the end");
    }

    /// The SCREENS list above covers every text box in app.slint: a box added on another
    /// screen has to be added there too, so it's tested.
    #[test]
    fn screens_list_every_text_box_in_the_app() {
        let src = include_str!("../../android/ui/app.slint");
        let sites = text_box_sites(src);
        let listed: usize = SCREENS.iter().map(|s| s.boxes.len()).sum();
        assert_eq!(
            listed, sites,
            "app.slint has {sites} text boxes but the screens in ui-test/src/lib.rs list {listed}: add the new box (by its \
             placeholder text) to the screen that shows it in SCREENS, so it's checked that it keeps the keyboard"
        );
    }

    /// How many text boxes app.slint places: uses of LineEdit, TextInput and TextEdit in the
    /// window, plus uses of its own components that hold one (such as StationField), counted
    /// once each rather than for the box inside.
    fn text_box_sites(src: &str) -> usize {
        // Top-level components: (name, body).
        let mut comps: Vec<(String, String)> = Vec::new();
        for line in src.lines() {
            let head = line
                .strip_prefix("export component ")
                .or_else(|| line.strip_prefix("component "));
            if let Some(h) = head {
                comps.push((
                    h.split_whitespace().next().unwrap_or("").to_string(),
                    String::new(),
                ));
            } else if let Some(c) = comps.last_mut() {
                c.1.push_str(line);
                c.1.push('\n');
            }
        }
        let uses = |body: &str, ty: &str| -> usize {
            body.lines()
                .map(|l| l.split("//").next().unwrap_or(""))
                .map(|l| {
                    let mut n = 0;
                    let mut rest = l;
                    while let Some(i) = rest.find(ty) {
                        let before = rest[..i].chars().last();
                        let after = rest[i + ty.len()..].trim_start();
                        let word_start =
                            before.map_or(true, |c| !(c.is_alphanumeric() || c == '-' || c == '_'));
                        if word_start && after.starts_with('{') {
                            n += 1;
                        }
                        rest = &rest[i + ty.len()..];
                    }
                    n
                })
                .sum()
        };
        let mut types: Vec<String> = vec!["LineEdit".into(), "TextInput".into(), "TextEdit".into()];
        loop {
            let more: Vec<String> = comps
                .iter()
                .filter(|(name, body)| {
                    name != "AppWindow"
                        && !types.contains(name)
                        && types.iter().any(|t| uses(body, t) > 0)
                })
                .map(|(name, _)| name.clone())
                .collect();
            if more.is_empty() {
                break;
            }
            types.extend(more);
        }
        let window = &comps
            .iter()
            .find(|(n, _)| n == "AppWindow")
            .expect("AppWindow in app.slint")
            .1;
        types.iter().map(|t| uses(window, t)).sum()
    }

    #[test]
    fn counts_text_box_sites() {
        let src = "component Field inherits Rectangle {\n  f := LineEdit { }\n}\ncomponent Other inherits Rectangle {\n  Text { }\n}\n\
                   export component AppWindow inherits Window {\n  Field { }\n  a := Field {\n  }\n  LineEdit {}\n  // LineEdit { }\n  Other { }\n}\n";
        assert_eq!(text_box_sites(src), 3);
    }
}

#[cfg(test)]
mod contrast {
    //! Every look's colours meet WCAG AA (4.5:1) for writing: on the page, on cards, on
    //! buttons, in the header and the tabs, small print, and live news in its colours.

    use super::*;
    use slint::{Brush, Color, ComponentHandle};

    fn colours(b: &Brush) -> Vec<Color> {
        match b {
            Brush::SolidColor(c) => vec![*c],
            Brush::LinearGradient(g) => g.stops().map(|s| s.color).collect(),
            Brush::RadialGradient(g) => g.stops().map(|s| s.color).collect(),
            _ => vec![],
        }
    }

    /// `fg` drawn over `bg` (bg taken as solid).
    fn over(fg: Color, bg: Color) -> Color {
        let a = fg.alpha() as f32 / 255.0;
        let mix = |f: u8, b: u8| (f as f32 * a + b as f32 * (1.0 - a)).round() as u8;
        Color::from_rgb_u8(mix(fg.red(), bg.red()), mix(fg.green(), bg.green()), mix(fg.blue(), bg.blue()))
    }

    fn lum(c: Color) -> f64 {
        let ch = |v: u8| {
            let v = v as f64 / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * ch(c.red()) + 0.7152 * ch(c.green()) + 0.0722 * ch(c.blue())
    }

    fn ratio(a: Color, b: Color) -> f64 {
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// The worst contrast of `fg` over each colour of `bg`, `bg` itself over `under` when
    /// it's see-through.
    fn worst(fg: &Brush, bg: &Brush, under: &Brush) -> f64 {
        let mut w = f64::MAX;
        for u in colours(under) {
            for b in colours(bg) {
                let b = over(b, u);
                for f in colours(fg) {
                    w = w.min(ratio(over(f, b), b));
                }
            }
        }
        w
    }

    #[test]
    fn every_look_reads_well() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        let mut problems = Vec::new();
        for (dark, id) in [false, true].into_iter().flat_map(|d| (0..12).map(move |i| (d, i))) {
            app.set_dark_mode(dark);
            app.set_look(id);
            // Let `changed look` pick the light or dark colours, as on the phone.
            i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
            slint::platform::update_timers_and_animations();
            let l = app.global::<Look>();
            let (page, surface) = (l.get_page(), l.get_surface());
            // Dark mode gives every look dark pages; off, only the always-dark looks have them.
            let page_lum = colours(&page).into_iter().map(lum).fold(0.0, f64::max);
            let always_dark = matches!(id, 1 | 3 | 8);
            if (dark || always_dark) && page_lum > 0.05 {
                problems.push(format!("look {id}, dark mode {dark}: the page is light ({page_lum:.2})"));
            }
            if !dark && !always_dark && page_lum < 0.5 {
                problems.push(format!("look {id}, dark mode {dark}: the page is dark ({page_lum:.2})"));
            }
            let id = format!("{id}{}", if dark { " (dark mode)" } else { "" });
            let t = app.global::<Tone>();
            for (what, c) in [("on time", t.get_good()), ("late", t.get_late()), ("warning", t.get_warn()), ("cancelled", t.get_bad()), ("bus", t.get_bus()), ("train", t.get_train())] {
                for (on, bg) in [("page", page.clone()), ("card", surface.clone())] {
                    let r = worst(&Brush::SolidColor(c), &bg, &page);
                    if r < 4.5 {
                        problems.push(format!("look {id}: {what} writing on the {on} is {r:.2}:1, needs 4.5"));
                    }
                }
            }
            let checks: [(&str, Brush, Brush, Brush, f64); 9] = [
                ("ink on the page", l.get_ink(), page.clone(), page.clone(), 4.5),
                ("ink on a card", l.get_ink(), surface.clone(), page.clone(), 4.5),
                ("accent on a card (headings, links)", l.get_accent(), surface.clone(), page.clone(), 4.5),
                ("button label on the accent", l.get_accent_ink(), l.get_accent(), page.clone(), 4.5),
                ("header title", l.get_header_ink(), l.get_header_bg(), page.clone(), 4.5),
                ("header small print", l.get_header_sub(), l.get_header_bg(), page.clone(), 4.5),
                ("tab names", l.get_nav_ink(), l.get_nav_bg(), page.clone(), 4.5),
                ("open tab", l.get_nav_active_ink(), l.get_nav_active_bg(), l.get_nav_bg(), 4.5),
                ("small print (ink at 0.75) on a card", {
                    let c = colours(&l.get_ink())[0];
                    Brush::SolidColor(c.with_alpha(0.75))
                }, surface.clone(), page.clone(), 4.5),
            ];
            for (what, fg, bg, under, min) in checks {
                let r = worst(&fg, &bg, &under);
                if r < min {
                    problems.push(format!("look {id}: {what} is {r:.2}:1, needs {min}"));
                }
            }
        }
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }
}

#[cfg(test)]
mod labels {
    //! A screen reader can name every button and tab, in every look, on every screen.

    use super::*;
    use i_slint_backend_testing::{AccessibleRole, ElementQuery};
    use slint::{ComponentHandle, VecModel};
    use std::rc::Rc;

    #[test]
    fn every_button_and_tab_has_a_name() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        app.window().set_size(slint::LogicalSize::new(420., 4000.));
        app.set_ready(true);
        app.set_favourites(Rc::new(VecModel::from(vec![FavRow { title: "Westall to Upfield".into(), tag: "Ride".into() }])).into());
        app.set_pin_can_ride(true);
        app.set_map_has_bikes(true);
        app.show().unwrap();
        let mut problems = Vec::new();
        let mut buttons = 0;
        for look in 0..12 {
            app.set_look(look);
            for tab in [0, 1, 3, 4, 5] {
                app.set_tab(tab);
                i_slint_backend_testing::mock_elapsed_time(std::time::Duration::from_millis(50));
                slint::platform::update_timers_and_animations();
                for role in [AccessibleRole::Button, AccessibleRole::Tab] {
                    for e in ElementQuery::from_root(&app).match_accessible_role(role).find_all() {
                        if e.size().width <= 0. || e.size().height <= 0. || e.computed_opacity() <= 0. {
                            continue;
                        }
                        buttons += 1;
                        if e.accessible_label().is_none_or(|l| l.trim().is_empty()) {
                            problems.push(format!("look {look}, tab {tab}: a {role:?} with no name ({:?})", e.id()));
                        }
                    }
                }
            }
        }
        eprintln!("labels: {buttons} buttons and tabs checked");
        problems.dedup();
        assert!(buttons > 100, "found only {buttons} buttons");
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }
}

#[cfg(test)]
mod big_text {
    //! With the phone's font size at its biggest (the app grows its writing up to 1.4 times),
    //! the main screens still fit a phone's width: words wrap onto more lines rather than
    //! push the screen wider than the phone, where they'd be cut off.

    use super::*;
    use i_slint_backend_testing::ElementQuery;
    use slint::{ComponentHandle, VecModel};
    use std::rc::Rc;
    use std::time::Duration;

    const WIDTH: f32 = 411.;

    #[test]
    fn main_screens_fit_the_width_with_the_biggest_writing() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        app.window().set_size(slint::LogicalSize::new(WIDTH, 914.));
        app.set_ready(true);
        app.global::<Type>().set_scale(1.4);
        app.show().unwrap();
        let leg = LegRow { depart: "08:12".into(), ..Default::default() };
        let row = OptionRow {
            arrive: "09:03".into(),
            minutes: "51".into(),
            changes: "1".into(),
            has_journey: true,
            depart_in: "Leaves in 7 min".into(),
            depart_mins: 7,
            day: "tomorrow".into(),
            platform: "3".into(),
            first: true,
            shown: true,
            others: 3,
            legs: Rc::new(VecModel::from(vec![leg])).into(),
            ..Default::default()
        };
        let mut problems = Vec::new();
        for look in super::keyboard::looks() {
            app.set_look(look);
            for (tab, planned) in [(0, false), (0, true), (3, false), (4, false), (5, false)] {
                app.set_tab(tab);
                let rows = if planned { vec![row.clone()] } else { vec![] };
                app.set_results(Rc::new(VecModel::from(rows)).into());
                for _ in 0..6 {
                    i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
                    slint::platform::update_timers_and_animations();
                }
                for e in ElementQuery::from_root(&app).match_descendants().find_all() {
                    let (p, s) = (e.absolute_position(), e.size());
                    if s.width <= 0. || s.height <= 0. || e.computed_opacity() <= 0. {
                        continue;
                    }
                    if p.x + s.width > WIDTH + 0.5 {
                        problems.push(format!(
                            "look {look}, tab {tab}{}: {} {:?} reaches {:.0} px",
                            if planned { " with trains planned" } else { "" },
                            e.type_name().unwrap_or_default(),
                            e.accessible_label().unwrap_or_default(),
                            p.x + s.width
                        ));
                        break;
                    }
                }
            }
        }
        assert!(problems.is_empty(), "wider than the phone:\n{}", problems.join("\n"));
    }

    /// A setting's choices open in the app's own list, which picks with one tap and sets the
    /// setting; a long choice wraps rather than making the Settings card wider than the phone.
    #[test]
    fn a_setting_s_choices_open_in_a_list_that_fits_and_picks() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        app.window().set_size(slint::LogicalSize::new(WIDTH, 914.));
        app.set_ready(true);
        app.global::<Type>().set_scale(1.4);
        app.show().unwrap();
        let long = |n: i32| slint::SharedString::from(format!("{n} minutes slower than the fastest way there, or any other long words"));
        app.set_cutoff_choices(Rc::new(VecModel::from(vec![long(10), long(20), long(30)])).into());
        app.set_cutoff_index(0);
        let tick = || {
            for _ in 0..6 {
                i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
                slint::platform::update_timers_and_animations();
            }
        };
        for look in super::keyboard::looks() {
            app.set_look(look);
            app.set_tab(3);
            tick();
            for e in ElementQuery::from_root(&app).match_descendants().find_all() {
                let (p, sz) = (e.absolute_position(), e.size());
                if sz.width > 0. && sz.height > 0. && e.computed_opacity() > 0. {
                    assert!(p.x + sz.width <= WIDTH + 0.5, "look {look}: {:?} {:?} reaches {}", e.type_name(), e.accessible_label(), p.x + sz.width);
                }
            }
        }
        // Picking, in the default look at the usual size, with the setting on screen.
        app.set_look(0);
        app.global::<Type>().set_scale(1.0);
        app.set_tab(3);
        tick();
        let boxes = ElementQuery::from_root(&app).match_descendants().match_accessible_role(i_slint_backend_testing::AccessibleRole::Combobox).find_all();
        let labels: Vec<String> = boxes.iter().map(|e| e.accessible_label().unwrap_or_default().to_string()).collect();
        let open = boxes
            .into_iter()
            .find(|e| e.accessible_label().is_some_and(|l| l == "Show change options up to"))
            .unwrap_or_else(|| panic!("the setting, among {labels:?}"));
        open.invoke_accessible_default_action();
        tick();
        let choice = ElementQuery::from_root(&app)
            .match_descendants()
            .match_accessible_role(i_slint_backend_testing::AccessibleRole::Button)
            .match_accessible_label(long(20).as_str())
            .find_first()
            .expect("the list of choices");
        choice.invoke_accessible_default_action();
        tick();
        assert_eq!(app.get_cutoff_index(), 1);
        assert!(ElementQuery::from_root(&app).match_descendants().match_accessible_role(i_slint_backend_testing::AccessibleRole::Button).match_accessible_label(long(30).as_str()).find_first().is_none(), "the list closes");
    }

}

#[cfg(test)]
#[path = "../../android/src/access.rs"]
mod access;

#[cfg(test)]
mod talkback {
    //! What TalkBack is told about the screens (android/src/access.rs), and that its double
    //! taps and scrolls work.
    use super::access::{self, Action};
    use super::*;
    use slint::ComponentHandle;
    use std::time::Duration;

    const W: f32 = 411.;
    const H: f32 = 914.;

    fn tick() {
        for _ in 0..6 {
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
            slint::platform::update_timers_and_animations();
        }
    }

    #[test]
    fn talkback_reads_the_screen_in_order_and_acts_on_it() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        app.window().set_size(slint::LogicalSize::new(W, H));
        app.set_ready(true);
        app.show().unwrap();
        app.set_city_choices(std::rc::Rc::new(slint::VecModel::from(vec![slint::SharedString::from("Melbourne"), "Sydney".into()])).into());
        app.set_tab(3);
        tick();
        let (nodes, elements) = access::walk(&app, W, H);
        assert_eq!(nodes.len(), elements.len());
        assert!(nodes.len() > 10, "{nodes:#?}");
        // The tabs at the bottom are read, once each, before the page: the four of them, so
        // a long page never stands between TalkBack and the tabs.
        let tabs: Vec<&str> = nodes.iter().filter(|n| n.kind == "tab").map(|n| n.label.as_str()).collect();
        assert_eq!(tabs, ["Explore", "Plan", "Pinned", "Settings, open"], "{nodes:#?}");
        let saved = nodes.iter().position(|n| n.kind == "tab" && n.label == "Pinned").expect("the Pinned tab");
        assert!(!nodes.iter().any(|n| n.kind == "text" && n.label == "Pinned"), "the tab's own writing isn't read twice");
        let city = nodes.iter().position(|n| n.kind == "combo" && n.label == "City").expect("the City box");
        assert!(saved < city, "the tabs first");
        assert_eq!(nodes[city].value, "Melbourne");
        // Settings scrolls, so the City box is in a scrolling part.
        let scroll = nodes[city].parent.expect("in the scrolling part");
        assert_eq!(nodes[scroll].kind, "scroll");
        // Nothing below the screen.
        assert!(nodes.iter().all(|n| n.rect[1] < H));
        // Parents come before their children.
        assert!(nodes.iter().enumerate().all(|(i, n)| n.parent.is_none_or(|p| p < i)));
        let text = access::encode(7, &nodes, 2.0);
        assert!(text.starts_with("ATP-A11Y 7\n"));
        assert_eq!(text.lines().count(), nodes.len() + 1);
        assert!(text.lines().all(|l| l.starts_with("ATP") || l.split('\t').count() == 13));
        // Settings' group titles are headings, for TalkBack's moving by headings; the rest isn't.
        assert!(nodes.iter().any(|n| n.heading && n.kind == "text"), "{nodes:#?}");
        assert!(nodes.iter().all(|n| !n.heading || n.kind == "text"), "{nodes:#?}");
        // The box's title isn't read again on its own ("City", then "City, Melbourne").
        assert!(!nodes.iter().any(|n| n.kind == "text" && n.label == "City" && !n.quiet), "{nodes:#?}");
        // The title is written inside the box's own row, so it goes with the box whether or not
        // it's scrolled into view, rather than coming and going.
        assert!(!nodes.iter().any(|n| n.kind == "text" && n.label == "City"), "{nodes:#?}");
        // Settings goes on below the screen and not above it.
        assert_eq!(nodes[scroll].value, "f");

        // A scroll moves the page on.
        let before = nodes[city].rect[1];
        access::act(app.window(), &elements[scroll], Action::Forward);
        tick();
        let (after, _) = access::walk(&app, W, H);
        let moved = access::find(&after, "combo", "City").map(|n| n.rect[1]);
        assert!(moved.is_none_or(|y| y < before), "scrolled forward: {before} -> {moved:?}");
        access::act(app.window(), &access::walk(&app, W, H).1[scroll], Action::Backward);
        tick();
        // To the end and back to the top, as TalkBack coming in from below or above.
        access::act(app.window(), &access::walk(&app, W, H).1[scroll], Action::End);
        tick();
        let (end, _) = access::walk(&app, W, H);
        assert_eq!(end[scroll].value, "b", "at the end it only scrolls back");
        access::act(app.window(), &access::walk(&app, W, H).1[scroll], Action::Top);
        tick();
        assert_eq!(access::walk(&app, W, H).0[scroll].value, "f", "back at the top");

        // A double tap on the Pinned tab opens it.
        let (nodes, elements) = access::walk(&app, W, H);
        let pinned = nodes.iter().position(|n| n.kind == "tab" && n.label == "Pinned").unwrap();
        access::act(app.window(), &elements[pinned], Action::Click);
        tick();
        assert_eq!(app.get_tab(), 4);
    }

    #[test]
    fn the_plan_screen_says_what_each_thing_is() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        app.window().set_size(slint::LogicalSize::new(W, H));
        app.set_ready(true);
        app.show().unwrap();
        tick();
        let (nodes, _) = access::walk(&app, W, H);
        assert!(access::find(&nodes, "edit", "From").is_some(), "{nodes:#?}");
        assert!(access::find(&nodes, "edit", "To").is_some(), "{nodes:#?}");
        // Symbols aren't read out.
        assert!(nodes.iter().any(|n| n.label == "Swap") && nodes.iter().any(|n| n.label == "Save trip"), "{nodes:#?}");
        // A box with something typed in it has its clear button, by name.
        app.set_from_text("Richmond".into());
        tick();
        let (typed, elements) = access::walk(&app, W, H);
        let clear = typed.iter().position(|n| n.kind == "button" && n.label == "Clear From").unwrap_or_else(|| panic!("{typed:#?}"));
        access::act(app.window(), &elements[clear], Action::Click);
        tick();
        assert_eq!(app.get_from_text().as_str(), "", "the clear button empties the box");
        // Today is the one picked of Today and Tomorrow.
        let today = access::find(&nodes, "button", "Today").expect("Today");
        let tomorrow = access::find(&nodes, "button", "Tomorrow").expect("Tomorrow");
        assert!(today.selected && !tomorrow.selected);
        assert_eq!(access::speakable("⇅ Swap"), "Swap");
        assert_eq!(access::offset_words("Tram 75, 4 min, 14:46, -8"), "Tram 75, 4 min, 14:46, 8 min early");
        assert_eq!(access::offset_words("+3"), "3 min late");
        assert_eq!(access::offset_words("+0"), "on time");
        assert_eq!(access::offset_words("Route 3-8, +1"), "Route 3-8, 1 min late");
        // Train, Ride and Both, with the one chosen said; none with public transport only.
        // The chosen one is selected, not renamed, so TalkBack keeps its place on a tapped chip.
        assert!(access::find(&nodes, "button", "Train").is_some_and(|n| n.selected), "{nodes:#?}");
        assert!(access::find(&nodes, "button", "Ride").is_some_and(|n| !n.selected), "{nodes:#?}");
        assert!(access::find(&nodes, "button", "Ride").is_some() && access::find(&nodes, "button", "Both").is_some(), "{nodes:#?}");
        app.set_sections(1);
        tick();
        assert!(access::find(&access::walk(&app, W, H).0, "button", "Ride").is_none());
        app.set_sections(0);
        // A saved trip under the boxes, by name, with what it plans with, its way back and Remove.
        app.set_favourites(std::rc::Rc::new(slint::VecModel::from(vec![FavRow { title: "Westall → Upfield".into(), tag: "Ride".into() }])).into());
        tick();
        let (saved, _) = access::walk(&app, W, H);
        assert!(saved.iter().any(|n| n.kind == "button" && n.label.starts_with("Plan Westall") && n.label.ends_with("Ride")), "{saved:#?}");
        assert!(saved.iter().any(|n| n.kind == "button" && n.label.starts_with("Way back, Westall")), "{saved:#?}");
        assert!(saved.iter().any(|n| n.kind == "button" && n.label.starts_with("Remove Westall")), "{saved:#?}");
        app.set_favourites(std::rc::Rc::new(slint::VecModel::<FavRow>::default()).into());
        assert_eq!(access::speakable("Next train 15 min · arrives 09:25"), "Next train 15 min, arrives 09:25");

        // The map: its buttons are read, with names, but not what's drawn on it.
        app.set_tab(1);
        tick();
        let (nodes, _) = access::walk(&app, W, H);
        assert!(access::find(&nodes, "button", "Zoom in").is_some() && access::find(&nodes, "button", "Zoom out").is_some(), "{nodes:#?}");
        assert!(access::find(&nodes, "edit", "Search stops or places").is_some(), "{nodes:#?}");
        assert!(!nodes.iter().any(|n| n.label.contains("80 px")), "the map's scale isn't read: {nodes:#?}");
        // The kinds of transport on the left, then the zoom buttons on the right, not by turns.
        let at = |l: &str| nodes.iter().position(|n| n.label.starts_with(l)).unwrap_or_else(|| panic!("{l}: {nodes:#?}"));
        assert!(at("Trains") < at("Buses") && at("Buses") < at("Zoom in"), "{nodes:#?}");

        // A departure near you is one item, and a line named for where it goes says it once.
        app.set_tab(0);
        let dep = |line: &str, to: &str| NearbyDep { line: line.into(), headsign: to.into(), mins: "4 min".into(), time: "08:12".into(), platform: "2".into(), ..Default::default() };
        let stop = NearbyStop {
            name: "Richmond".into(),
            away: "300 m".into(),
            deps: std::rc::Rc::new(slint::VecModel::from(vec![dep("Frankston", "Frankston"), dep("Sandringham", "Flinders Street")])).into(),
        };
        app.set_nearby(std::rc::Rc::new(slint::VecModel::from(vec![stop])).into());
        tick();
        let (nodes, _) = access::walk(&app, W, H);
        let rows: Vec<&str> = nodes.iter().map(|n| n.label.as_str()).filter(|l| l.contains("Frankston") || l.contains("Sandringham")).collect();
        assert_eq!(rows, ["Frankston, 4 min, 08:12, platform 2", "Sandringham to Flinders Street, 4 min, 08:12, platform 2"], "{nodes:#?}");
        assert!(!nodes.iter().any(|n| n.label == "4 min"), "the row's parts aren't read again");
    }

    /// Plan plans trains, rides or both on one page: another kind of plan, or another set of
    /// sections, starts it at the top rather than leaving it scrolled past its end.
    #[test]
    fn plan_starts_at_the_top_for_another_kind_of_plan() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        app.window().set_size(slint::LogicalSize::new(W, H));
        app.set_ready(true);
        app.global::<Type>().set_scale(1.4);
        app.show().unwrap();
        let scroll_of = |app: &AppWindow| {
            let (nodes, elements) = access::walk(app, W, H);
            nodes.iter().position(|n| n.kind == "scroll").map(|i| (nodes[i].value.clone(), elements[i].clone()))
        };
        app.set_tab(0);
        tick();
        if let Some((_, e)) = scroll_of(&app) {
            access::act(app.window(), &e, Action::End);
            tick();
        }
        app.set_plan_mode(1);
        tick();
        let back = scroll_of(&app).map(|(v, _)| v).unwrap_or_default();
        assert!(!back.contains('b'), "Plan after Ride was chosen: {back:?}");
        app.set_plan_mode(0);
        app.set_tab(0);
        tick();
        if let Some((_, e)) = scroll_of(&app) {
            access::act(app.window(), &e, Action::End);
            tick();
        }
        app.set_sections(2);
        tick();
        app.set_sections(0);
        app.set_tab(0);
        tick();
        let back = scroll_of(&app).map(|(v, _)| v).unwrap_or_default();
        assert!(!back.contains('b'), "Plan after the sections changed: {back:?}");
    }

    #[test]
    fn a_dialog_hides_what_is_under_it() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        app.window().set_size(slint::LogicalSize::new(W, H));
        app.set_ready(true);
        app.show().unwrap();
        app.set_ask_home(true);
        tick();
        let (nodes, _) = access::walk(&app, W, H);
        assert!(access::find(&nodes, "button", "Later").is_some() || nodes.iter().any(|n| n.label == "Later"), "{nodes:#?}");
        assert!(!nodes.iter().any(|n| n.kind == "tab"), "the tabs under the dialog aren't read: {nodes:#?}");
    }
}

#[cfg(test)]
mod network_map {
    //! The Map tab's network map: Street map and Network map, then the kinds the city has.

    use super::*;
    use i_slint_backend_testing::{AccessibleRole, ElementQuery};
    use slint::ComponentHandle;
    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Duration;

    fn tick() {
        for _ in 0..4 {
            i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(50));
            slint::platform::update_timers_and_animations();
        }
    }

    fn press(app: &AppWindow, label: &str) -> bool {
        let b = ElementQuery::from_root(app)
            .match_descendants()
            .match_accessible_role(AccessibleRole::Button)
            .match_predicate({
                let label = label.to_string();
                move |e| e.accessible_label().is_some_and(|l| l == label || l.starts_with(&format!("{label},")))
            })
            .find_first();
        match b {
            Some(b) => {
                b.invoke_accessible_default_action();
                tick();
                true
            }
            None => false,
        }
    }

    #[test]
    fn network_map_offers_the_kinds_the_city_has() {
        i_slint_backend_testing::init_no_event_loop();
        let app = AppWindow::new().unwrap();
        app.window().set_size(slint::LogicalSize::new(411., 914.));
        app.set_ready(true);
        app.show().unwrap();
        let chosen = Rc::new(Cell::new(-2));
        app.on_network_chosen({
            let chosen = chosen.clone();
            let weak = app.as_weak();
            move |k| {
                chosen.set(k);
                weak.unwrap().set_network_pick(k);
            }
        });
        // A city with trams and buses but no trains (as Canberra's light rail with buses).
        app.set_map_has_trains(false);
        app.set_map_has_trams(true);
        app.set_map_has_buses(true);
        app.set_map_has_ferries(false);
        for look in super::keyboard::looks() {
            app.set_look(look);
            app.set_tab(1);
            app.set_network_pick(-1);
            tick();
            assert!(!press(&app, "Trams"), "look {look}: kinds show before the network map is chosen");
            assert!(press(&app, "Network map"), "look {look}: no Network map button");
            assert_eq!(chosen.get(), 1, "look {look}: the first kind the city has");
            assert!(!press(&app, "Trains"), "look {look}: Trains offered in a city without them");
            assert!(press(&app, "Buses"), "look {look}");
            assert_eq!(chosen.get(), 2);
            assert!(press(&app, "Street map"), "look {look}");
            assert_eq!(chosen.get(), -1);
        }
    }
}
