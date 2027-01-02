//! The worker that runs the adapters of debuggers, one session at a time.

mod breakpoints;
mod client;
mod session;

use neruvik_debugger::{ACT, Act, END, NEXT, START, Start, Started, Update, identity};
use neruvik_locales::_rust_i18n_try_translate;
use neruvik_plugin_api::EXECUTION;
use neruvik_plugin_sdk::runtime::{self, Plugin, Request, error, result};
use rust_i18n::_tr as _rust_i18n_t;
use rust_i18n::t;
use session::Session;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The session, and who waits for what is new in it.
#[derive(Default)]
struct Slot {
    number: u64,
    session: Option<Session>,
    /// The request that gets the next update.
    asked: Option<u64>,
    /// No session starts any more.
    closed: bool,
}

impl Slot {
    /// Tells what is new to the one who waits for it.
    fn tell(&mut self) -> io::Result<()> {
        if let Some(id) = self.asked
            && let Some(update) = self.session.as_mut().and_then(Session::update)
        {
            self.asked = None;
            return result(id, &update);
        }
        Ok(())
    }

    /// Takes the session away. Dropping it ends the adapter, which can take a moment.
    fn take(&mut self) -> Option<Session> {
        if let Some(id) = self.asked.take() {
            // It fails only when the editor is gone.
            let _ = result(id, &over());
        }
        self.number = 0;
        self.session.take()
    }
}

fn over() -> Update {
    Update {
        ended: true,
        ..Update::default()
    }
}

#[derive(Clone, Default)]
struct Desk {
    slot: Arc<Mutex<Slot>>,
    /// One session starts after another.
    starting: Arc<Mutex<()>>,
}

impl Desk {
    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a session in place of the one before, and follows its adapter.
    fn run(&self, id: u64, start: Start) -> io::Result<()> {
        let starting = self.starting.lock();
        let before = self.slot().take();
        drop(before);
        rust_i18n::set_locale(&start.locale);
        let (number, command) = (start.session, start.adapter.command.join(" "));
        let (session, messages) = match Session::start(start) {
            Ok(started) => started,
            Err(reason) => {
                let reason = t!("debugger.error.adapter", command = command, error = reason);
                return error(id, EXECUTION, &reason);
            }
        };
        let adapter = session.adapter();
        {
            let mut slot = self.slot();
            if slot.closed {
                drop(slot);
                drop(session);
                return Ok(());
            }
            slot.number = number;
            slot.session = Some(session);
        }
        drop(starting);
        result(id, &Started { adapter })?;
        for message in messages {
            let mut slot = self.slot();
            if slot.number != number {
                return Ok(());
            }
            if let Some(session) = &mut slot.session {
                session::handle(session, &message);
            }
            slot.tell()?;
        }
        let mut slot = self.slot();
        if slot.number == number
            && let Some(session) = &mut slot.session
        {
            session.adapter_ended();
        }
        slot.tell()
    }
}

fn spawn(job: impl FnOnce() -> io::Result<()> + Send + 'static) -> io::Result<()> {
    let thread = std::thread::Builder::new().name("debugger".into());
    // Writing fails only when the editor is gone, and the worker ends with it.
    thread.spawn(move || drop(job())).map(drop)
}

impl Plugin for Desk {
    fn request(&mut self, request: Request) -> io::Result<()> {
        let invalid = || error(request.id, -32602, "Invalid parameters");
        match request.method.as_str() {
            START => {
                let Ok(start) = request.params::<Start>() else {
                    return invalid();
                };
                let desk = self.clone();
                spawn(move || desk.run(request.id, start))
            }
            NEXT => {
                let Ok(number) = request.params::<u64>() else {
                    return invalid();
                };
                let mut slot = self.slot();
                if slot.number != number {
                    return result(request.id, &over());
                }
                slot.asked = Some(request.id);
                slot.tell()
            }
            ACT => {
                let Ok(act) = request.params::<Act>() else {
                    return invalid();
                };
                let mut slot = self.slot();
                if slot.number == act.session
                    && let Some(session) = &mut slot.session
                {
                    session.act(act.number, act.action);
                }
                slot.tell()?;
                result(request.id, &())
            }
            END => {
                let Ok(number) = request.params::<u64>() else {
                    return invalid();
                };
                let mut slot = self.slot();
                let session = (slot.number == number).then(|| slot.take());
                spawn(move || {
                    drop(session);
                    result(request.id, &())
                })
            }
            _ => error(request.id, -32601, "Unknown debugger method"),
        }
    }

    fn cancel(&mut self, id: u64) -> io::Result<()> {
        self.slot().asked.take_if(|asked| *asked == id);
        Ok(())
    }

    fn shutdown(&mut self) -> io::Result<()> {
        let session = {
            let mut slot = self.slot();
            slot.closed = true;
            slot.take()
        };
        drop(session);
        Ok(())
    }
}

fn main() -> io::Result<()> {
    let mut desk = Desk::default();
    let served = runtime::serve(&identity(), &mut desk);
    // The editor can be gone without a word, and no program stays behind.
    desk.shutdown()?;
    served
}
