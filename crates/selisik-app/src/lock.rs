//! The PIN that is asked for before connecting, and what disconnects when
//! nobody is there. Both are set in the `[security]` part of the configuration.

use crate::overlay::{Dialog, Run};
use crate::{State, Workspace};
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::*;
use selisik_core::connection::SavedConnection;
use selisik_core::pin::{hash_pin, is_pin};
use selisik_ui::controls::*;
use selisik_ui::icons;
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

/// When a key or the mouse was last used, in any window.
pub(crate) struct LastInput(pub Instant);

impl Global for LastInput {}

pub(crate) enum PinTask {
    Create,
    Connect(Box<SavedConnection>),
    Update,
}

pub(crate) struct PinForm {
    task: PinTask,
    pub first: Entity<InputState>,
    second: Entity<InputState>,
    /// Which of them can be read.
    shown: [bool; 2],
    busy: bool,
    error: Option<String>,
}

impl PinForm {
    /// Whether it cannot be closed without an answer.
    pub fn stays(&self) -> bool {
        matches!(self.task, PinTask::Create)
    }

    pub fn icon(&self) -> char {
        match self.task {
            PinTask::Create => icons::LOCK,
            PinTask::Connect(_) => icons::LOCK_OPEN,
            PinTask::Update => icons::EDIT,
        }
    }

    pub fn title(&self) -> &'static str {
        match self.task {
            PinTask::Create => "Create your PIN",
            PinTask::Connect(_) => "Please input your PIN",
            PinTask::Update => "Update your PIN",
        }
    }
}

fn shortest(cx: &App) -> usize {
    State::get(cx).config.number("security.minPinLength") as usize
}

/// Whether connecting needs a PIN.
pub(crate) fn is_locked(cx: &App) -> bool {
    State::get(cx).config.text("security.lockMode") == "pin"
}

impl Workspace {
    /// Asks for a new PIN if there has to be one.
    pub(crate) fn start_lock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if is_locked(cx) {
            let hash = State::get(cx).database.pin_hash();
            if let Some(None) = self.check(hash, window, cx) {
                self.open_pin(PinTask::Create, window, cx);
            }
        }
        let config = &State::get(cx).config;
        let is_on = |name: &str| config.bool(&format!("security.{name}"));
        let (idle, suspend) = (is_on("disconnectOnIdle"), is_on("disconnectOnSuspend"));
        if is_on("disconnectOnLock") {
            tracing::warn!("security.disconnectOnLock is not supported yet");
        }
        if !idle && !suspend {
            return;
        }
        let seconds = |name: &str| {
            let seconds = config.number(&format!("security.{name}"));
            Duration::from_secs_f64(seconds.clamp(1., 1e6))
        };
        let limit = seconds("idleThresholdSeconds");
        let step = match idle {
            true => seconds("idleCheckIntervalSeconds"),
            false => Duration::from_secs(5),
        };
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let before = (SystemTime::now(), Instant::now());
                cx.background_executor().timer(step).await;
                // This clock stands still while the computer sleeps.
                let awake = before.1.elapsed();
                let passed = before.0.elapsed().unwrap_or_default();
                let slept = suspend && passed > awake + Duration::from_secs(10);
                let checked = this.update_in(cx, |this, window, cx| {
                    let now = cx.background_executor().now();
                    let last = cx.try_global::<LastInput>().map(|last| last.0);
                    let unused = last.map(|last| now.saturating_duration_since(last));
                    if slept {
                        this.lock_out("System was suspended", window, cx);
                    } else if idle && unused.is_some_and(|unused| unused > limit) {
                        this.lock_out("User has been idle", window, cx);
                    }
                });
                if checked.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn lock_out(&mut self, reason: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.session.is_none() {
            return;
        }
        tracing::info!("Disconnected: {reason}");
        self.dialog = None;
        self.menu = None;
        self.disconnect(window, cx);
        let close: Run = Rc::new(|_, _, _| {});
        let text = format!("Disconnected: {reason}");
        // Stays, because nobody is there to see it.
        self.toast_with(Tone::Warning, text, vec![("Close", close)], window, cx);
    }

    pub(crate) fn open_pin(&mut self, task: PinTask, window: &mut Window, cx: &mut Context<Self>) {
        let enter = format!("Enter at least {} characters", shortest(cx));
        let (first, second) = match task {
            PinTask::Create => (enter, "Enter PIN again to confirm".into()),
            PinTask::Connect(_) => ("Enter your PIN".into(), String::new()),
            PinTask::Update => ("Enter your current PIN".into(), enter),
        };
        let mut input = |placeholder: String| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .masked(true)
            })
        };
        let form = PinForm {
            task,
            first: input(first),
            second: input(second),
            shown: [false; 2],
            busy: false,
            error: None,
        };
        self.open_dialog(Dialog::Pin(form), window, cx);
    }

    /// Connects, after the PIN if there is one.
    pub(crate) fn connect(
        &mut self,
        connection: SavedConnection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !is_locked(cx) {
            return self.connect_now(connection, window, cx);
        }
        let hash = State::get(cx).database.pin_hash();
        match self.check(hash, window, cx) {
            Some(Some(_)) => {
                self.open_pin(PinTask::Connect(Box::new(connection)), window, cx);
            }
            Some(None) => self.open_pin(PinTask::Create, window, cx),
            None => {}
        }
    }

    fn pin_form(&mut self) -> Option<&mut PinForm> {
        match &mut self.dialog {
            Some(Dialog::Pin(form)) => Some(form),
            _ => None,
        }
    }

    fn pin_problem(&mut self, problem: impl Into<String>, cx: &mut Context<Self>) {
        if let Some(form) = self.pin_form() {
            form.busy = false;
            form.error = Some(problem.into());
        }
        cx.notify();
    }

    pub(crate) fn submit_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let least = shortest(cx);
        let hash = State::get(cx).database.pin_hash();
        let Some(hash) = self.check(hash, window, cx) else {
            return;
        };
        let Some(form) = self.pin_form().filter(|form| !form.busy) else {
            return;
        };
        let creates = matches!(form.task, PinTask::Create);
        let connects = matches!(form.task, PinTask::Connect(_));
        let (first, second) = (form.first.clone(), form.second.clone());
        let first = first.read(cx).value().to_string();
        let second = second.read(cx).value().to_string();
        if creates && hash.is_some() {
            // Another window was faster.
            self.close_dialog(window, cx);
            let text = "A PIN already exists. It was not changed.";
            return self.toast(Tone::Warning, text, window, cx);
        }
        let new = if creates { &first } else { &second };
        if connects && first.is_empty() {
            return self.pin_problem("PIN is required", cx);
        }
        if !connects && new.chars().count() < least {
            let text = format!("PIN must be at least {least} characters long");
            return self.pin_problem(text, cx);
        }
        if creates && first != second {
            return self.pin_problem("PINs do not match", cx);
        }
        if let Some(form) = self.pin_form() {
            (form.busy, form.error) = (true, None);
        }
        let work = async move {
            let work = move || {
                if let Some(hash) = &hash
                    && !is_pin(&first, hash)
                {
                    return Err(match connects {
                        true => "Incorrect PIN.".into(),
                        false => "Old pin is incorrect".into(),
                    });
                }
                match connects {
                    true => Ok(None),
                    false => hash_pin(if creates { &first } else { &second }).map(Some),
                }
            };
            let done = tokio::task::spawn_blocking(work).await;
            done.map_err(|error| error.to_string())?
        };
        let done = move |this: &mut Self,
                         result: Result<Option<String>, String>,
                         window: &mut Window,
                         cx: &mut Context<Self>| {
            // Nothing happens if the dialog was closed.
            if this.pin_form().is_none() {
                return;
            }
            match result {
                Err(problem) => this.pin_problem(problem, cx),
                Ok(Some(hash)) => {
                    let saved = State::get(cx).database.save_pin_hash(&hash);
                    if let Err(error) = saved {
                        return this.pin_problem(error.to_string(), cx);
                    }
                    this.close_dialog(window, cx);
                    let text = if creates {
                        "PIN created"
                    } else {
                        "PIN updated"
                    };
                    this.toast(Tone::Success, text, window, cx);
                }
                Ok(None) => {
                    let dialog = this.dialog.take();
                    this.close_dialog(window, cx);
                    if let Some(Dialog::Pin(PinForm {
                        task: PinTask::Connect(connection),
                        ..
                    })) = dialog
                    {
                        this.connect_now(*connection, window, cx);
                    }
                }
            }
        };
        self.run(work, done, window, cx);
        cx.notify();
    }

    fn render_pin_field(
        form: &PinForm,
        index: usize,
        label: &'static str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (glyph, name) = match form.shown[index] {
            true => (icons::VISIBILITY_OFF, "Hide PIN"),
            false => (icons::VISIBILITY, "Show PIN"),
        };
        let eye = icon_button(("pin-eye", index), glyph, name, 14., cx)
            .mr(z(6.))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(form) = this.pin_form() {
                    form.shown[index] = !form.shown[index];
                    let masked = !form.shown[index];
                    let input = if index == 0 {
                        &form.first
                    } else {
                        &form.second
                    };
                    let input = input.clone();
                    input.update(cx, |input, cx| input.set_masked(masked, window, cx));
                }
                cx.notify();
            }))
            .seen();
        let input = if index == 0 {
            &form.first
        } else {
            &form.second
        };
        let field = text_field(("pin", index), input, Some(eye), window, cx);
        labeled(label, field).into_any_element()
    }

    pub(crate) fn render_pin(
        &self,
        form: &PinForm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let about = match form.task {
            PinTask::Create => {
                "Create a secure PIN to protect your database connections. This PIN will be \
                 required whenever you connect to any database."
            }
            PinTask::Connect(_) => "Enter your PIN to connect to the database.",
            PinTask::Update => {
                "Enter your current PIN and choose a new one. Your new PIN will be required for \
                 all future database connections."
            }
        };
        let mut body = vec![div().child(about).into_any_element()];
        if let Some(error) = &form.error {
            body.push(error_box("pin-error", error.clone(), cx));
        }
        let info = |text: &'static str, cx: &App| {
            alert(Tone::Info, Some(icons::INFO_OUTLINE), text, cx).into_any_element()
        };
        match form.task {
            PinTask::Create => {
                body.push(Self::render_pin_field(form, 0, "PIN", window, cx));
                body.push(Self::render_pin_field(form, 1, "Confirm PIN", window, cx));
                let text = "Only a hash of your PIN is stored on your device.";
                body.push(info(text, cx));
                let text = "Make sure to remember your PIN - if you lose it, it CANNOT be \
                            recovered. To reset it, quit Selisik and delete its data folder. \
                            This also deletes saved connections and queries.";
                let warning = alert(Tone::Warning, Some(icons::WARNING), text, cx);
                body.push(warning.into_any_element());
            }
            PinTask::Connect(_) => {
                body.push(Self::render_pin_field(form, 0, "PIN", window, cx));
                let folder = State::get(cx).data_dir.display();
                let text = format!(
                    "Forgot your PIN? To reset it, quit Selisik and delete its data folder, \
                     {folder}. This also deletes saved connections and queries."
                );
                body.push(crate::tools::note(text, cx).into_any_element());
            }
            PinTask::Update => {
                body.push(Self::render_pin_field(form, 0, "Current PIN", window, cx));
                body.push(Self::render_pin_field(form, 1, "New PIN", window, cx));
                let text = "Only a hash of your new PIN is stored on your device. If the current \
                            PIN is lost, quit Selisik and delete its data folder. This also \
                            deletes saved connections and queries.";
                body.push(info(text, cx));
            }
        }
        body
    }
}
