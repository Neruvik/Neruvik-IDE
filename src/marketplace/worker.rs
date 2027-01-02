use super::catalog::Source;
use super::store::{Package, Permit, Snapshot, Store, now};
use super::transfer::{self, Prepared};
use egui::Context;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

pub(super) enum Task {
    Add(Source, String),
    Unsubscribe(i64),
    ChangeToken(i64, Source, String),
    Hours(u32),
    Refresh,
    Install(Box<Package>),
    /// Verifies the package again and stages it. The number tells the attempts apart.
    Prepare(Box<Package>, u64),
    Rollback(String),
    Remove(String),
    /// Turns the plugin with this SHA-256 on: the person allowed it to run.
    Allow {
        plugin: String,
        sha256: String,
    },
    Disable(String),
}

pub(super) enum Event {
    Snapshot(Snapshot),
    Error(String),
    /// The plugin with this ID was installed or updated.
    Installed(String),
    Prepared {
        plugin: String,
        ticket: u64,
        result: Result<Box<Prepared>, String>,
    },
}

pub(super) fn start(directory: PathBuf, ctx: Context) -> (SyncSender<Task>, Receiver<Event>) {
    let (submit, inbox) = mpsc::sync_channel(8);
    let (outbox, events) = mpsc::channel();
    std::thread::spawn(move || {
        let emit = |event| {
            let _ = outbox.send(event);
            ctx.request_repaint();
        };
        if let Err(error) = run(&directory, &inbox, &emit) {
            emit(Event::Error(error));
        }
    });
    (submit, events)
}

fn run(directory: &Path, inbox: &Receiver<Task>, emit: &impl Fn(Event)) -> Result<(), String> {
    let database = directory.join("catalog.sqlite3");
    let store = Store::open(&database)?;
    let client = transfer::client()?;
    publish(&store, emit);
    let mut automatic = Instant::now();
    let mut manual = false;
    let mut refreshing = None;
    loop {
        if completed_refresh(&mut refreshing, emit) {
            publish(&store, emit);
        }
        let wait = if refreshing.is_some() {
            Duration::from_millis(200)
        } else {
            Duration::from_secs(2)
        };
        match inbox.recv_timeout(wait) {
            Ok(Task::Refresh) => manual = true,
            Ok(task) => {
                match &task {
                    Task::Add(..) => automatic = Instant::now(),
                    Task::ChangeToken(..) => manual = true,
                    _ => {}
                }
                let result = apply(&store, directory, &client, task);
                report(&store, result, emit);
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if refreshing.is_none() && (manual || Instant::now() >= automatic) {
            refreshing = Some(refresh_background(database.clone(), client.clone(), manual));
            automatic = Instant::now() + Duration::from_secs(60);
            manual = false;
        }
    }
    Ok(())
}

type Refresh = Receiver<Result<bool, String>>;

fn completed_refresh(flight: &mut Option<Refresh>, emit: &impl Fn(Event)) -> bool {
    let Some(receiver) = flight else { return false };
    let result = match receiver.try_recv() {
        Ok(result) => result,
        Err(mpsc::TryRecvError::Empty) => return false,
        Err(mpsc::TryRecvError::Disconnected) => Err(t!("marketplace.error.refresh").into_owned()),
    };
    *flight = None;
    match result {
        Ok(changed) => changed,
        Err(error) => {
            emit(Event::Error(error));
            false
        }
    }
}

fn refresh_background(
    database: PathBuf,
    client: reqwest::blocking::Client,
    force: bool,
) -> Refresh {
    let (outbox, inbox) = mpsc::channel();
    std::thread::spawn(move || {
        let result =
            Store::open(&database).and_then(|mut store| refresh(&mut store, &client, force));
        let _ = outbox.send(result);
    });
    inbox
}

fn publish(store: &Store, emit: &impl Fn(Event)) {
    match store.snapshot() {
        Ok(snapshot) => emit(Event::Snapshot(snapshot)),
        Err(error) => emit(Event::Error(error)),
    }
}

/// Tells what became of a task. The new list goes first: the page goes to a plugin that was just
/// installed, and would choose another one while the list does not have it.
pub(super) fn report(store: &Store, result: Result<Option<Event>, String>, emit: &impl Fn(Event)) {
    publish(store, emit);
    match result {
        Ok(Some(event)) => emit(event),
        Ok(None) => {}
        Err(error) => emit(Event::Error(error)),
    }
}

fn refresh(
    store: &mut Store,
    client: &reqwest::blocking::Client,
    force: bool,
) -> Result<bool, String> {
    let max_age = i64::from(store.hours()?) * 3600;
    let mut refreshed = false;
    for subscription in store.sources()? {
        if !force && !stale(subscription.checked, now(), max_age) {
            continue;
        }
        if let Err(error) = transfer::refresh(store, client, &subscription) {
            store.checked(subscription.id, Some(&error))?;
        }
        refreshed = true;
    }
    Ok(refreshed)
}

fn stale(checked: i64, now: i64, max_age: i64) -> bool {
    checked == 0 || now < checked || now.saturating_sub(checked) >= max_age
}

fn apply(
    store: &Store,
    directory: &Path,
    client: &reqwest::blocking::Client,
    task: Task,
) -> Result<Option<Event>, String> {
    match task {
        Task::Add(source, token) => {
            let id = store.subscribe(&source)?;
            if source.authenticated
                && !token.is_empty()
                && let Err(error) = transfer::set_token(&source, &token)
            {
                store.unsubscribe(id)?;
                return Err(error);
            }
        }
        Task::Unsubscribe(id) => {
            if let Some(record) = store.sources()?.into_iter().find(|source| source.id == id) {
                store.unsubscribe(id)?;
                transfer::remove_token(&record.source)?;
            }
        }
        Task::ChangeToken(id, source, token) => {
            if !store.sources()?.into_iter().any(|record| record.id == id) {
                return Err(t!("marketplace.error.expired").into_owned());
            }
            transfer::set_token(&source, &token)?;
            store.refresh_due(id)?;
        }
        Task::Hours(hours) => store.set_hours(hours.clamp(1, 168))?,
        Task::Install(package) => {
            install(store, directory, client, &package)?;
            return Ok(Some(Event::Installed(package.release.id)));
        }
        Task::Prepare(package, ticket) => {
            let result = prepare_activation(store, directory, &package).map(Box::new);
            return Ok(Some(Event::Prepared {
                plugin: package.release.id,
                ticket,
                result,
            }));
        }
        Task::Rollback(plugin) => {
            let previous = store
                .installations()?
                .into_iter()
                .find(|record| record.package.release.id == plugin)
                .and_then(|record| record.previous)
                .ok_or_else(|| t!("marketplace.error.rollback").into_owned())?;
            transfer::prepare(directory, &previous)?;
            store.rollback(&plugin, &previous)?;
        }
        Task::Remove(plugin) => store.remove(&plugin)?,
        Task::Allow { plugin, sha256 } => store.allow(&plugin, &sha256)?,
        Task::Disable(plugin) => store.disable(&plugin)?,
        Task::Refresh => {}
    }
    Ok(None)
}

pub(super) fn install(
    store: &Store,
    cache: &Path,
    client: &reqwest::blocking::Client,
    selection: &Package,
) -> Result<(), String> {
    // Refreshes can change the catalog while a button is being rendered.
    let package = store
        .snapshot()?
        .releases
        .into_iter()
        .find(|candidate| {
            candidate.same_source(selection) && candidate.release == selection.release
        })
        .ok_or_else(|| t!("marketplace.error.expired").into_owned())?;
    store.validate_upgrade(&package)?;
    transfer::cache_package(cache, client, &package)?;
    transfer::prepare(cache, &package)?;
    store.save_package(&package)
}

pub(super) fn prepare_activation(
    store: &Store,
    cache: &Path,
    selection: &Package,
) -> Result<Prepared, String> {
    let record = store
        .installations()?
        .into_iter()
        .find(|record| {
            record.permit() == Permit::On
                && record.package.same_source(selection)
                && record.package.release == selection.release
        })
        .ok_or_else(|| t!("marketplace.error.not_installed").into_owned())?;
    transfer::prepare(cache, &record.package)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_is_due_on_first_launch_and_at_the_interval() {
        assert!(stale(0, 100, 21_600));
        assert!(stale(200, 100, 21_600));
        assert!(!stale(100, 21_699, 21_600));
        assert!(stale(100, 21_700, 21_600));
    }
}
