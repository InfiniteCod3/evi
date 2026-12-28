//! Silent Typing for Evi on Phoenix: others don't see "is typing…" while you type.
//!
//! Evi does the hiding: while `Resource::HideTyping` is registered, Phoenix doesn't make its typing
//! request. This keeps that registration in step with the setting, and adds /silenttyping and a
//! button by the message box to flip it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use evi_plugin::extensions::commands::{Command, Outcome, Shape};
use evi_plugin::extensions::ui::{Image, Mount, Node, Widget};
use evi_plugin::extensions::{Action, Error, Event, Handle, Input, Query, Reply, Resource};
use evi_plugin::*;
use serde_json::Value;

const ENABLED: &str = "enabled";
const SHOW_BUTTON: &str = "showButton";
const HIDE: u32 = 1;
const COMMAND: u32 = 2;
const SAVE: u32 = 3;
const BUTTON: u32 = 4;

/// A keyboard, crossed out while typing is hidden: the slash has a transparent gap around it
const KEYBOARD_OFF: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><mask id="dl-silent-typing-slash"><rect width="24" height="24" fill="white"/><path d="M3 3 21 21" stroke="black" stroke-width="5"/></mask><path fill-rule="evenodd" mask="url(#dl-silent-typing-slash)" d="M3 6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h18a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2H3Zm2 3h2v2H5V9Zm4 0h2v2H9V9Zm4 0h2v2h-2V9Zm4 0h2v2h-2V9ZM5 13h2v2H5v-2Zm4 0h6v2H9v-2Zm8 0h2v2h-2v-2Z"/><path d="M3 3 21 21" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>"#;
const KEYBOARD: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path fill-rule="evenodd" d="M3 6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h18a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2H3Zm2 3h2v2H5V9Zm4 0h2v2H9V9Zm4 0h2v2h-2V9Zm4 0h2v2h-2V9ZM5 13h2v2H5v-2Zm4 0h6v2H9v-2Zm8 0h2v2h-2v-2Z"/></svg>"#;

pub struct SilentTyping {
    evi: Evi,
    /// Whether typing should be hidden: the setting, or what it was just switched to. Like
    /// `show_button`, only stored with `hiding` locked.
    on: AtomicBool,
    /// Whether the setting asks for the button
    show_button: AtomicBool,
    /// What the setting said when Evi last passed it on
    saved: AtomicBool,
    /// Held while typing is hidden: dropping it shows it again
    hiding: Mutex<Option<Handle>>,
    /// Held while the button is by the message box
    button: Mutex<Option<Handle>>,
    /// Whether this Evi, on this Phoenix, can hide it at all
    works: bool,
    _command: Option<Handle>,
}

impl SilentTyping {
    /// Without `show`, the button stays as it is
    fn apply(&self, on: bool, show: Option<bool>) {
        {
            let mut hiding = self.hiding.lock().unwrap_or_else(|e| e.into_inner());
            self.on.store(on, Ordering::Relaxed);
            if let Some(show) = show {
                self.show_button.store(show, Ordering::Relaxed);
            }
            if !on {
                *hiding = None;
            } else if hiding.is_none() && self.works {
                match self.evi.register(HIDE, Resource::HideTyping) {
                    Ok(handle) => *hiding = Some(handle),
                    Err(e) => self.evi.log(&format!("couldn't hide typing: {e:?}")),
                }
            }
        }
        self.sync_button();
    }

    /// Without a button (an Evi or a Phoenix that has no place for it) the rest still works
    fn sync_button(&self) {
        let mut slot = self.button.lock().unwrap_or_else(|e| e.into_inner());
        // Read with the lock held, so whoever is last here draws what holds now
        if !self.show_button.load(Ordering::Relaxed) || !self.works {
            *slot = None;
            return;
        }
        let view = button_view(self.on.load(Ordering::Relaxed));
        if slot.as_ref().is_some_and(|h| h.update(view.clone()).is_ok()) {
            return;
        }
        // The old one goes first, so there are never two
        drop(slot.take());
        *slot = self.evi.register(BUTTON, view).ok();
    }

    /// What the setting says now, whatever was switched since and not saved
    fn setting_on(&self) -> bool {
        match self.evi.query::<Value>(Query::Setting(ENABLED.into())) {
            // Null while it was never changed
            Ok(value) => value.as_bool().unwrap_or(true),
            Err(_) => self.saved.load(Ordering::Relaxed),
        }
    }

    /// Evi keeps what's registered when the account changes. Should it ever have let go of it, this
    /// registers it again, without a moment in which typing shows when it hasn't. A switch that
    /// wasn't saved yet is dropped without a `Completed` then, so this goes by the setting.
    fn renew(&self) {
        {
            let mut hiding = self.hiding.lock().unwrap_or_else(|e| e.into_inner());
            if hiding.as_ref().is_some_and(|h| matches!(h.update(Resource::HideTyping), Err(Error::Missing))) {
                *hiding = None;
            }
        }
        self.apply(self.setting_on(), None);
    }

    /// Flips it, and says what it is now
    fn toggle(&self) -> &'static str {
        self.toggle_with_tone().0
    }

    fn toggle_with_tone(&self) -> (&'static str, Tone) {
        if !self.works {
            return ("Silent Typing doesn't work on this version of Discord yet.", Tone::Failure);
        }
        let on = !self.on.load(Ordering::Relaxed);
        // Saved as the setting, so Evi's switch and the next start agree
        if self.evi.perform(SAVE, Action::SetSetting { key: ENABLED.into(), value: on.into() }).is_err() {
            return ("Couldn't change Silent Typing. Try its switch in Evi's settings.", Tone::Failure);
        }
        self.switch(on)
    }

    fn switch(&self, on: bool) -> (&'static str, Tone) {
        self.apply(on, None);
        self.evi.refresh();
        if on {
            ("Silent typing is on: others won't see you typing.", Tone::Success)
        } else {
            ("Silent typing is off.", Tone::Info)
        }
    }
}

fn keyboard_svg(on: bool) -> &'static str {
    if on { KEYBOARD_OFF } else { KEYBOARD }
}

fn button_view(on: bool) -> Resource {
    Resource::View { at: Mount::ComposerActions, root: Node::new(1, Widget::Icon(Image::Svg(keyboard_svg(on).into()))) }
}

/// Both settings are on until switched off
fn setting(json: &str, key: &str) -> bool {
    serde_json::from_str::<Value>(json).ok().and_then(|v| v.get(key)?.as_bool()).unwrap_or(true)
}

fn enabled(json: &str) -> bool {
    setting(json, ENABLED)
}

fn show_button(json: &str) -> bool {
    setting(json, SHOW_BUTTON)
}

impl Plugin for SilentTyping {
    fn new(evi: Evi) -> Self {
        let command = Command { name: "silenttyping".into(), description: "Turn silent typing on or off".into(), icon: None, shape: Shape::Options(vec![]) };
        SilentTyping {
            evi,
            on: AtomicBool::new(true),
            show_button: AtomicBool::new(true),
            saved: AtomicBool::new(true),
            hiding: Mutex::new(None),
            button: Mutex::new(None),
            works: evi.probe(&Resource::HideTyping).is_ok(),
            _command: evi.register(COMMAND, Resource::Command(command)).ok(),
        }
    }

    fn settings(&self, json: &str) {
        let on = enabled(json);
        self.saved.store(on, Ordering::Relaxed);
        self.apply(on, Some(show_button(json)));
    }

    fn options(&self) -> Vec<Opt> {
        vec![
            Opt::switch(ENABLED, "Hide that you're typing", "Others don't see \"is typing…\" while you write. /silenttyping turns this on and off too.", true),
            Opt::switch(SHOW_BUTTON, "Chat bar button", "A keyboard button in the chat bar that toggles silent typing.", true),
        ]
    }

    fn panel(&self) -> Vec<Row> {
        if self.works {
            return Vec::new();
        }
        vec![Row::info("Not working yet", "Evi can't hide typing on this version of Discord yet, so others still see it.")]
    }

    fn extension(&self, event: Event) -> Reply {
        match event {
            Event::Run { tag: COMMAND, .. } => Reply::Command(Outcome::Reply(self.toggle().into())),
            Event::Input { tag: BUTTON, input: Input::Header(_) | Input::Press, .. } => {
                let (text, tone) = self.toggle_with_tone();
                self.evi.notice(Notice::toast(text, tone));
                Reply::Handled
            }
            // It couldn't be saved: back to what the setting still says
            Event::Completed { tag: SAVE, result: Err(_) } => {
                self.switch(self.setting_on());
                Reply::Handled
            }
            Event::AccountChanged(account) if account != 0 => {
                self.renew();
                Reply::Handled
            }
            _ => Reply::Pass,
        }
    }
}

export!(SilentTyping);

#[cfg(test)]
mod tests {
    use super::*;

    /// As if this Evi could hide typing. The test Evi still refuses every call, so nothing registers.
    fn working() -> SilentTyping {
        let mut p = SilentTyping::new(Evi::for_tests());
        p.works = true;
        p.settings("{}");
        p
    }

    fn click(input: Input) -> Event {
        Event::Input { tag: BUTTON, node: 1, input, here: None }
    }

    #[test]
    fn on_unless_switched_off() {
        assert!(enabled("{}"));
        assert!(enabled("not json"));
        assert!(enabled(r#"{"enabled":true,"showButton":false}"#));
        assert!(!enabled(r#"{"enabled":false}"#));
    }

    #[test]
    fn button_unless_switched_off() {
        assert!(show_button("{}"));
        assert!(show_button("not json"));
        assert!(show_button(r#"{"enabled":false,"showButton":true}"#));
        assert!(!show_button(r#"{"showButton":false}"#));
    }

    #[test]
    fn says_so_where_it_cant_hide() {
        // The test Evi has no extensions, like an Evi from before HideTyping
        let p = SilentTyping::new(Evi::for_tests());
        p.settings("{}");
        assert!(p.hiding.lock().unwrap().is_none());
        assert!(p.button.lock().unwrap().is_none());
        assert_eq!(p.panel().len(), 1);
        assert!(p.toggle().contains("doesn't work"));
        assert!(p.on.load(Ordering::Relaxed), "a refused toggle changes nothing");
    }

    #[test]
    fn both_keyboards_are_svgs_evi_takes() {
        for on in [true, false] {
            let svg = keyboard_svg(on);
            assert!(svg.len() < 8192);
            assert!(svg.contains("fill-rule=\"evenodd\""));
            for jsx in ["fillRule", "strokeWidth", "strokeLinecap", "className"] {
                assert!(!svg.contains(jsx), "{jsx}");
            }
            button_view(on).validate().unwrap();
        }
        let (crossed, plain) = (keyboard_svg(true), keyboard_svg(false));
        for part in ["<mask", "stroke-width=\"2\"", "stroke-linecap=\"round\"", "M3 3 21 21"] {
            assert!(crossed.contains(part) && !plain.contains(part), "{part}");
        }
    }

    #[test]
    fn a_click_never_opens_the_dialog() {
        let p = working();
        assert_eq!(p.extension(click(Input::Press)), Reply::Handled);
        assert!(p.on.load(Ordering::Relaxed), "it couldn't be saved, so nothing changed");
        assert!(matches!(p.toggle_with_tone(), (text, Tone::Failure) if text.contains("Couldn't change")));
        assert_eq!(p.extension(click(Input::Toggled(true))), Reply::Pass);
    }

    #[test]
    fn switching_says_what_it_is_now() {
        let p = working();
        assert!(matches!(p.switch(false), ("Silent typing is off.", Tone::Info)));
        assert!(!p.on.load(Ordering::Relaxed));
        assert!(matches!(p.switch(true), (text, Tone::Success) if text.contains("is on")));
        assert!(p.on.load(Ordering::Relaxed));
    }

    #[test]
    fn back_to_the_setting_when_it_isnt_saved() {
        let p = working();
        p.settings(r#"{"showButton":false}"#);
        p.switch(false);
        assert_eq!(p.extension(Event::Completed { tag: SAVE, result: Ok(Value::Null) }), Reply::Pass);
        assert!(!p.on.load(Ordering::Relaxed));
        assert_eq!(p.extension(Event::Completed { tag: SAVE, result: Err(Error::Refused) }), Reply::Handled);
        assert!(p.on.load(Ordering::Relaxed));
        assert!(!p.show_button.load(Ordering::Relaxed), "the other setting stays");
        // The second of two quick clicks fails as well
        assert_eq!(p.extension(Event::Completed { tag: SAVE, result: Err(Error::Refused) }), Reply::Handled);
        assert!(p.on.load(Ordering::Relaxed), "still what the setting says");
    }

    #[test]
    fn another_account_drops_what_wasnt_saved() {
        let p = working();
        p.switch(false);
        assert_eq!(p.extension(Event::AccountChanged(5)), Reply::Handled);
        assert!(p.on.load(Ordering::Relaxed));
    }

    #[test]
    fn another_account_keeps_the_settings() {
        let p = working();
        p.settings(r#"{"enabled":false,"showButton":false}"#);
        assert_eq!(p.extension(Event::AccountChanged(0)), Reply::Pass);
        assert_eq!(p.extension(Event::AccountChanged(5)), Reply::Handled);
        assert!(!p.on.load(Ordering::Relaxed) && !p.show_button.load(Ordering::Relaxed));
    }
}
