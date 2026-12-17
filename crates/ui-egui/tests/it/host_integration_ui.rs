//! The window an agent shares: "changed by another program" with Reload / Keep my version, the
//! Start menu offer, and "Let agents control this window".

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};

use egui_kittest::Harness;
use filmcraft_engine::Session;
use filmcraft_ui_egui::FilmcraftApp;
use filmcraft_ui_egui::agent_control::{Host as AgentHost, Started};
use filmcraft_ui_egui::control::ControlRequest;
use filmcraft_ui_egui::start_menu::{Host as StartMenuHost, Status};
use serde_json::{Value, json};

struct Driver {
    harness: Harness<'static, FilmcraftApp>,
    tx: Sender<ControlRequest>,
}

impl Driver {
    fn new(app: FilmcraftApp) -> Self {
        let (tx, rx) = channel();
        let app = app.with_control(rx);
        let harness = Harness::builder().with_size(egui::vec2(1600.0, 980.0)).with_max_steps(10_000).build_eframe(move |cc| {
            filmcraft_ui_egui::framework::install_headless(&cc.egui_ctx);
            app
        });
        let mut d = Driver { harness, tx };
        d.frames(4);
        d
    }
    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            let ctx = self.harness.ctx.clone();
            let mut raw = std::mem::take(self.harness.input_mut());
            eframe::App::raw_input_hook(self.harness.state_mut(), &ctx, &mut raw);
            *self.harness.input_mut() = raw;
            self.harness.step();
        }
    }
    fn call(&mut self, method: &str, params: Value) -> Value {
        let (req, reply) = ControlRequest::new(method, params.clone());
        self.tx.send(req).unwrap();
        for _ in 0..600 {
            self.frames(1);
            if let Ok(v) = reply.try_recv() {
                return v;
            }
        }
        panic!("no reply to {method} {params}");
    }
    fn exec(&mut self, command: &str, params: Value) -> Value {
        self.call("engine.execute", json!({"command": command, "params": params}))
    }
    fn ids(&mut self, prefix: &str) -> Vec<String> {
        let v = self.call("ui.elements", json!({"prefix": prefix}));
        assert_eq!(v["ok"], json!(true), "{v}");
        v["result"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_string()).collect()
    }
    fn click(&mut self, id: &str) {
        let v = self.call("ui.click", json!({"id": id}));
        assert_eq!(v["ok"], json!(true), "{id}: {v}");
        self.frames(3);
    }
    fn app(&mut self) -> &mut FilmcraftApp {
        self.harness.state_mut()
    }
}

/// A saved demo project, and a second session that saves over the same file.
fn saved_project() -> (tempfile::TempDir, String, FilmcraftApp) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("p.fcproj").to_string_lossy().into_owned();
    let mut session = Session::default();
    session.execute("file.openDemoProject", json!({})).unwrap();
    session.execute("file.saveAs", json!({"path": path})).unwrap();
    (dir, path, FilmcraftApp::new(session, &egui::Context::default()))
}

fn other_program_saves(path: &str) -> Session {
    let mut other = Session::default();
    other.execute("file.open", json!({"path": path})).unwrap();
    other.execute("sequence.addEdit", json!({"seconds": 2.0})).unwrap();
    other.execute("file.save", json!({})).unwrap();
    other
}

#[test]
fn our_own_save_does_not_ask_but_another_programs_does_and_reload_loads_it() {
    let (_dir, path, app) = saved_project();
    let mut d = Driver::new(app);
    assert!(!d.app().check_external_change());
    d.exec("sequence.addEdit", json!({"seconds": 1.0}));
    d.exec("file.save", json!({}));
    assert!(!d.app().check_external_change(), "Maku's own save is not a change by another program");
    d.frames(3);
    assert!(d.ids("externalChange").is_empty());

    let other = other_program_saves(&path);
    assert!(d.app().check_external_change());
    d.frames(3);
    let ids = d.ids("externalChange");
    assert!(
        ids.contains(&"externalChange".to_string()) && ids.contains(&"externalChange.reload".to_string()) && ids.contains(&"externalChange.keep".to_string()),
        "{ids:?}"
    );
    assert_ne!(*d.app().session.project, *other.project, "not loaded until asked");

    d.click("externalChange.reload");
    assert_eq!(*d.app().session.project, *other.project, "Reload loads the other program's version");
    assert!(!d.app().external_change_pending());
    assert!(d.ids("externalChange").is_empty());
    assert!(!d.app().check_external_change(), "after reloading nothing is pending");
}

#[test]
fn keep_my_version_is_not_asked_again_for_the_same_outside_version() {
    let (_dir, path, app) = saved_project();
    let mut d = Driver::new(app);
    other_program_saves(&path);
    assert!(d.app().check_external_change());
    d.frames(3);
    let mine = d.app().session.project.clone();
    d.click("externalChange.keep");
    assert!(!d.app().external_change_pending());
    assert!(!d.app().check_external_change(), "the same outside version stays ignored");
    assert_eq!(*d.app().session.project, *mine, "my version is untouched");
    // a further outside save is a new version and asks again
    std::thread::sleep(std::time::Duration::from_millis(30));
    other_program_saves(&path);
    assert!(d.app().check_external_change());
}

#[test]
fn the_command_reloads_for_agents_and_the_cli_bridge() {
    let (_dir, path, app) = saved_project();
    let mut d = Driver::new(app);
    let other = other_program_saves(&path);
    let reply = d.exec("file.reloadFromDisk", json!({}));
    assert_eq!(reply["ok"], json!(true), "{reply}");
    assert_eq!(*d.app().session.project, *other.project);
}

fn fake_start_menu(status: Rc<Cell<Status>>, adds: Rc<Cell<u32>>, offer_on_first_start: bool) -> StartMenuHost {
    let (reported, added) = (status.clone(), status);
    StartMenuHost {
        status: Box::new(move || reported.get()),
        add: Box::new(move || {
            adds.set(adds.get() + 1);
            added.set(Status::Added);
            Ok(Status::Added)
        }),
        remove: Box::new(|| Ok(Status::NotAdded)),
        offer_on_first_start,
        fcproj_status: None,
        fcproj_register: None,
        fcproj_unregister: None,
    }
}

#[test]
fn the_start_menu_offer_is_a_notice_made_once_and_never_to_an_agent_session() {
    let status = Rc::new(Cell::new(Status::NotAdded));
    let adds = Rc::new(Cell::new(0));
    let mut app = FilmcraftApp::new(Session::default(), &egui::Context::default());
    app.hooks.start_menu = Some(fake_start_menu(status.clone(), adds.clone(), true));
    let mut d = Driver::new(app);
    d.frames(2);
    let ids = d.ids("startMenuOffer");
    assert!(ids.contains(&"startMenuOffer.add".to_string()) && ids.contains(&"startMenuOffer.dismiss".to_string()), "{ids:?}");
    d.click("startMenuOffer.dismiss");
    assert!(d.ids("startMenuOffer").is_empty());
    assert_eq!(adds.get(), 0, "Not now adds nothing");
    assert!(d.app().session.prefs.general.start_menu_offer_answered, "and is not asked again");

    // Add to Start menu
    let mut app = FilmcraftApp::new(Session::default(), &egui::Context::default());
    app.hooks.start_menu = Some(fake_start_menu(Rc::new(Cell::new(Status::NotAdded)), adds.clone(), true));
    let mut d = Driver::new(app);
    d.click("startMenuOffer.add");
    assert_eq!(adds.get(), 1);
    assert!(d.ids("startMenuOffer").is_empty());

    // non-release build (offer_on_first_start = false): no offer
    let mut app = FilmcraftApp::new(Session::default(), &egui::Context::default());
    app.hooks.start_menu = Some(fake_start_menu(Rc::new(Cell::new(Status::NotAdded)), adds.clone(), false));
    let mut d = Driver::new(app);
    assert!(d.ids("startMenuOffer").is_empty(), "never offered on dev builds");

    // started with --control: no offer
    let mut app = FilmcraftApp::new(Session::default(), &egui::Context::default());
    app.hooks.start_menu = Some(fake_start_menu(Rc::new(Cell::new(Status::NotAdded)), adds.clone(), true));
    app.control_status = Some(filmcraft_ui_egui::ControlStatus { port: 9999, error: None });
    let mut d = Driver::new(app);
    assert!(d.ids("startMenuOffer").is_empty(), "never offered to an agent's own session");

    // a copy that is already in the Start menu is not asked
    let mut app = FilmcraftApp::new(Session::default(), &egui::Context::default());
    app.hooks.start_menu = Some(fake_start_menu(Rc::new(Cell::new(Status::Added)), adds, true));
    let mut d = Driver::new(app);
    assert!(d.ids("startMenuOffer").is_empty());
}

#[test]
fn the_start_menu_commands_work_without_the_gui_and_say_so_when_unavailable() {
    let adds = Rc::new(Cell::new(0));
    let mut app = FilmcraftApp::new(Session::default(), &egui::Context::default());
    app.hooks.start_menu = Some(fake_start_menu(Rc::new(Cell::new(Status::NotAdded)), adds.clone(), false));
    let mut d = Driver::new(app);
    let reply = d.exec("app.addToStartMenu", json!({}));
    assert_eq!(reply["ok"], json!(true), "{reply}");
    assert_eq!(reply["result"]["status"], "added");
    assert_eq!(adds.get(), 1);
    let reply = d.exec("app.removeFromStartMenu", json!({}));
    assert_eq!(reply["result"]["status"], "notAdded");

    let mut d = Driver::new(FilmcraftApp::new(Session::default(), &egui::Context::default()));
    let reply = d.exec("app.addToStartMenu", json!({}));
    assert_eq!(reply["ok"], json!(false), "no host: an honest error, not a success");
}

#[test]
fn letting_agents_control_the_window_starts_and_stops_the_listener() {
    let events: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let agent_tx: Rc<RefCell<Option<Sender<ControlRequest>>>> = Rc::default();
    let log = events.clone();
    let stopped = events.clone();
    let tx_slot = agent_tx.clone();
    let mut app = FilmcraftApp::new(Session::default(), &egui::Context::default());
    app.hooks.agent_control = Some(AgentHost {
        start: Box::new(move |_ctx| {
            log.borrow_mut().push("start");
            let (tx, rx) = channel();
            *tx_slot.borrow_mut() = Some(tx);
            Ok(Started { rx, port: 4242 })
        }),
        stop: Box::new(move || stopped.borrow_mut().push("stop")),
    });
    let mut d = Driver::new(app);
    assert!(events.borrow().is_empty(), "off by default");
    assert_eq!(d.app().agent_control_port(), None);

    d.exec("prefs.set", json!({"key": "general.agentControl", "value": true}));
    d.frames(2);
    assert_eq!(d.app().agent_control_port(), Some(4242));
    assert_eq!(*events.borrow(), ["start"], "started once, not on every frame");

    // a request arriving on the agent listener is answered while the setting is on
    let (req, reply) = ControlRequest::new("engine.execute", json!({"command": "prefs.get", "params": {"key": "general.agentControl"}}));
    agent_tx.borrow().as_ref().unwrap().send(req).unwrap();
    d.frames(2);
    let answered = reply.try_recv().unwrap();
    assert_eq!(answered["ok"], json!(true), "{answered}");
    assert_eq!(answered["result"], json!(true), "{answered}");

    d.exec("prefs.set", json!({"key": "general.agentControl", "value": false}));
    d.frames(2);
    assert_eq!(d.app().agent_control_port(), None);
    assert_eq!(*events.borrow(), ["start", "stop"]);
    // once stopped, the agent listener's receiver is dropped
    let (req, _reply) = ControlRequest::new("engine.execute", json!({"command": "prefs.get", "params": {"key": "general.agentControl"}}));
    assert!(agent_tx.borrow().as_ref().unwrap().send(req).is_err());
}

#[test]
fn a_listener_that_cannot_start_is_reported_and_not_retried_every_frame() {
    let tries = Rc::new(Cell::new(0));
    let counted = tries.clone();
    let mut app = FilmcraftApp::new(Session::default(), &egui::Context::default());
    app.hooks.agent_control = Some(AgentHost {
        start: Box::new(move |_ctx| {
            counted.set(counted.get() + 1);
            Err("no free port".into())
        }),
        stop: Box::new(|| {}),
    });
    let mut d = Driver::new(app);
    d.exec("prefs.set", json!({"key": "general.agentControl", "value": true}));
    d.frames(5);
    assert_eq!(tries.get(), 1);
    assert_eq!(d.app().agent_control_error(), Some("no free port"));
    assert_eq!(d.app().agent_control_port(), None);
}
