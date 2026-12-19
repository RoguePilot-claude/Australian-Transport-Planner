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
            name: "Trip",
            open: |a| a.set_tab(0),
            boxes: &[STATION, STATION, TIME],
            over: false,
        },
        Screen {
            name: "Map",
            open: |a| a.set_tab(1),
            boxes: &["Search stops or places"],
            over: false,
        },
        Screen {
            name: "Saved",
            open: |a| a.set_tab(2),
            boxes: &[TIME],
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
                a.set_tab(2);
                a.set_ask_home(true);
            },
            boxes: &[STATION, STATION],
            over: true,
        },
    ];

    /// Every look in Settings > Look (each picks one of the layouts), counted from the Look
    /// choices in app.slint so a new look is tested without adding it here.
    fn looks() -> std::ops::Range<i32> {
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
            app.set_tab(2);
            wait(1000);
            back(&app);
            wait(100);
            assert_eq!(
                app.get_tab(),
                home,
                "look {look}: Back from Saved after typing"
            );
        }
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
