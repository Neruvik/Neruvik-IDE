//! Tasks in the background: several agents at once, each in its own git worktree
//! (`.neruvik/worktrees`). A task goes from the queue to work, then waits for the person's
//! review, and only then is merged into the project's branch or proposed as a pull
//! request. Tasks run while Neruvik is open; the list survives a restart in
//! `.neruvik/tasks.json`, with the interrupted ones stopped.

use crate::{
    App, Context,
    agent::{self, Access, Engine},
    execution::{self, AgentTurn},
    git, guard, images, map, permission,
    preview::Answer,
    review::{self, Changed},
    specs, tools, usage,
    workspace::{self, Job},
    worktree::{self, Place},
};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

/// Tasks working at once unless the project says otherwise, and the most it may say.
pub const DEFAULT_PARALLEL: usize = 3;
pub const MAX_PARALLEL: usize = 6;
const FILE: &str = ".neruvik/tasks.json";
/// Git keeps commit subjects short; the title is cut to this many characters.
const SUBJECT: usize = 160;

const WORKTREE_NOTE: &str = "You are working in a separate copy of the repository (a git worktree), in parallel with other tasks. \
Do not switch branches. Neruvik will commit the work itself and, after review, merge the changes or open a pull request.";

/// Where the task's work goes once the person has reviewed it.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
pub enum Outcome {
    /// Straight into the project's branch, fast-forward.
    #[default]
    Merge,
    /// A pushed branch and a pull request (merge request on GitLab).
    PullRequest,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub enum State {
    /// Waiting for a free place.
    #[default]
    Queued,
    /// Git is making the task's checkout.
    Preparing,
    /// The agent works in the checkout.
    Working,
    /// Neruvik records the work as a commit on the task's branch.
    Committing,
    /// The work is on its branch and waits for the person.
    Review,
    /// Merging, or pushing and opening the pull request.
    Delivering,
    /// Taking the checkout and the branch away.
    Discarding,
    /// The merge stopped on these files, relative to the checkout; the rebase waits
    /// there until they are resolved, or the merge is given up.
    Conflicts(Vec<String>),
    Merged,
    /// The pull request's address.
    Proposed(String),
    Failed(String),
    /// Stopped by the person, or by Neruvik closing; the checkout keeps what was done.
    Stopped,
}

impl State {
    /// Neruvik is doing something for the task right now.
    pub fn running(&self) -> bool {
        matches!(
            self,
            Self::Preparing
                | Self::Working
                | Self::Committing
                | Self::Delivering
                | Self::Discarding
        )
    }

    /// Takes one of the places limited by the parallel setting.
    fn busy(&self) -> bool {
        matches!(self, Self::Preparing | Self::Working | Self::Committing)
    }

    pub fn finished(&self) -> bool {
        matches!(self, Self::Merged | Self::Proposed(_))
    }
}

/// Work Neruvik does for a task on a thread of its own.
enum Step {
    Prepared(Result<Place, String>),
    /// The work, or nothing when no file changed.
    Committed(Result<Option<Recorded>, String>),
    Delivered(Result<State, String>),
    Discarded(Result<(), String>),
    /// The merge with conflicts was given up.
    Aborted(Result<(), String>),
}

/// The work of a task as a commit, for the review.
struct Recorded {
    hash: String,
    files: Vec<Changed>,
    findings: Vec<guard::Finding>,
}

#[derive(Default, Deserialize, Serialize)]
pub struct Task {
    pub id: u64,
    pub title: String,
    /// What the agent is asked to do, in full.
    request: String,
    /// The spec task it came from; marked done once the work is delivered.
    pub source: Option<specs::TaskRef>,
    pub outcome: Outcome,
    pub place: Option<Place>,
    pub state: State,
    /// The CLI session, so a follow-up continues it.
    thread: Option<String>,
    /// The agent's last answer.
    pub answer: String,
    pub cost: f64,
    /// How long the agent worked, in seconds, without a run that still goes on.
    #[serde(default)]
    pub worked: u64,
    /// The commit with the work.
    #[serde(default)]
    pub commit: String,
    /// The files that the work changes.
    #[serde(default)]
    pub files: Vec<Changed>,
    /// What went wrong last, shown on the page while the task stays where it was.
    pub error: Option<String>,
    #[serde(skip)]
    pub turn: Option<AgentTurn>,
    #[serde(skip)]
    job: Option<Job>,
    #[serde(skip)]
    pub ask: Option<permission::Ask>,
    #[serde(skip)]
    step: Option<Receiver<Step>>,
    /// The person opened the changes since the last run: delivering is allowed.
    #[serde(skip)]
    pub reviewed: bool,
    /// The files that the person opened since the last run.
    #[serde(skip)]
    pub seen: BTreeSet<String>,
    #[serde(default)]
    pub findings: Vec<guard::Finding>,
    /// The follow-up being typed on the page.
    #[serde(skip)]
    pub follow_up: String,
    /// The answer as it is drawn.
    #[serde(skip)]
    pub shown: Answer,
    #[serde(skip)]
    stopping: bool,
    /// Work left in the checkout by an earlier run of Neruvik is committed once.
    #[serde(skip)]
    settled: bool,
}

impl Task {
    /// How long the agent worked, with the run that goes on.
    pub fn time(&self) -> Duration {
        let now = self.turn.as_ref().filter(|_| self.state == State::Working);
        let now = now.map_or(Duration::ZERO, |turn| turn.started.elapsed());
        Duration::from_secs(self.worked) + now
    }

    /// The person opened one of the changed files. With the last one, all is reviewed.
    fn see(&mut self, path: &str) {
        self.seen.insert(path.to_owned());
        self.reviewed |= self.files.iter().all(|file| self.seen.contains(&file.path));
    }

    /// What the task needs from the person.
    pub fn group(&self) -> Group {
        match self.state {
            State::Queued => Group::Queued,
            State::Working if self.ask.is_some() => Group::Waiting,
            State::Merged | State::Proposed(_) => Group::Delivered,
            _ if self.state.running() => Group::Working,
            _ => Group::Waiting,
        }
    }
}

/// How the list of tasks is divided.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Group {
    /// The person has to answer, review, resolve or decide.
    Waiting,
    Working,
    Queued,
    Delivered,
}

impl Group {
    pub const ALL: [Self; 4] = [Self::Waiting, Self::Working, Self::Queued, Self::Delivered];
}

/// The background tasks of the open project.
#[derive(Default)]
pub struct Board {
    pub tasks: Vec<Task>,
    next: u64,
    /// The list being typed in the dialog for new tasks.
    pub paste: String,
    /// That dialog is open.
    pub adding: bool,
    /// The task whose work is to be thrown away, once the person says yes.
    pub discarding: Option<u64>,
    /// Where new tasks' work goes.
    pub outcome: Outcome,
    /// Why queued tasks do not start, such as the daily budget.
    pub notice: Option<String>,
    /// The project's path in its repository, once asked.
    prefix: Option<String>,
    dirty: bool,
}

impl Board {
    /// Tasks Neruvik is working on, which closing Neruvik would interrupt.
    pub fn running(&self) -> usize {
        self.tasks
            .iter()
            .filter(|task| task.state.running())
            .count()
    }

    fn busy(&self) -> usize {
        self.tasks.iter().filter(|task| task.state.busy()).count()
    }

    pub fn add(&mut self, title: &str, request: String, source: Option<specs::TaskRef>) {
        self.next += 1;
        self.tasks.push(Task {
            id: self.next,
            title: title.trim().to_owned(),
            request,
            source,
            outcome: self.outcome,
            ..Task::default()
        });
        self.dirty = true;
    }

    /// Whether a spec task is already on the board and not finished or failed.
    pub fn has(&self, source: &specs::TaskRef) -> bool {
        self.tasks.iter().any(|task| {
            task.source
                .as_ref()
                .is_some_and(|item| item.spec == source.spec && item.text == source.text)
                && !matches!(task.state, State::Failed(_))
        })
    }

    /// The last task on the board that came from this one of a spec.
    pub fn of(&self, source: &specs::TaskRef) -> Option<&Task> {
        self.tasks.iter().rev().find(|task| {
            let from = task.source.as_ref();
            from.is_some_and(|item| item.spec == source.spec && item.text == source.text)
        })
    }

    pub fn find(&self, id: u64) -> Option<&Task> {
        self.tasks.iter().find(|task| task.id == id)
    }

    fn find_mut(&mut self, id: u64) -> Option<&mut Task> {
        self.tasks.iter_mut().find(|task| task.id == id)
    }

    /// The board kept in the project; tasks that were running are stopped now.
    pub fn load(root: &Path) -> Self {
        let mut tasks: Vec<Task> = workspace::read_json(&root.join(FILE)).unwrap_or_default();
        for task in &mut tasks {
            if task.state.running() {
                task.state = State::Stopped;
            }
            if task
                .place
                .as_ref()
                .is_some_and(|place| !place.is_valid() || !place.top(root).exists())
            {
                task.place = None;
            }
        }
        Self {
            next: tasks.iter().map(|task| task.id).max().unwrap_or(0),
            tasks,
            ..Self::default()
        }
    }

    fn save(&mut self, root: &Path) -> Result<(), String> {
        self.dirty = false;
        workspace::write_json(&root.join(FILE), &self.tasks).map_err(|error| error.to_string())
    }
}

/// The lines of a pasted list as tasks: bullets, check boxes and numbers go.
pub fn parse_list(text: &str) -> Vec<String> {
    text.lines()
        .map(|line| {
            let line = line.trim();
            let line = line
                .strip_prefix("- ")
                .or_else(|| line.strip_prefix("* "))
                .or_else(|| line.strip_prefix("• "))
                .unwrap_or(line)
                .trim_start();
            let line = ["[ ] ", "[x] ", "[X] "]
                .iter()
                .find_map(|mark| line.strip_prefix(mark))
                .unwrap_or(line);
            let digits = line.chars().take_while(char::is_ascii_digit).count();
            match line[digits..]
                .strip_prefix(". ")
                .or_else(|| line[digits..].strip_prefix(") "))
            {
                Some(rest) if digits > 0 => rest.trim().to_owned(),
                _ => line.to_owned(),
            }
        })
        .filter(|line| !line.is_empty())
        .collect()
}

/// The request for one line of a pasted list.
pub fn request(task: &str) -> String {
    agent::execute_prompt(&format!("{task}\n\n{WORKTREE_NOTE}"))
}

/// The request for a task from a spec, with the spec for context.
pub fn spec_request(spec: &str, task: &str) -> String {
    agent::execute_prompt(&format!(
        "Carry out one task from the specification in the project: {task}\n\n\
Change only what this task requires, and do not start the next ones.\n\n{WORKTREE_NOTE}\n\n\
Specification (checked tasks are already done):\n{spec}"
    ))
}

fn subject(title: &str) -> String {
    let line = title.lines().next().unwrap_or_default().trim();
    line.chars().take(SUBJECT).collect()
}

fn background(ctx: &Context, work: impl FnOnce() -> Step + Send + 'static) -> Receiver<Step> {
    let (sender, receiver) = mpsc::channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let _ = sender.send(work());
        ctx.request_repaint();
    });
    receiver
}

/// Record the work as the branch's commit, and scan it, on a thread.
fn commit_step(task: &mut Task, root: &Path, ctx: &Context) {
    let Some(place) = task.place.clone() else {
        task.state = State::Failed(t!("tasks.error.no_worktree").into_owned());
        return;
    };
    let root = root.to_path_buf();
    let message = subject(&task.title);
    task.state = State::Committing;
    task.step = Some(background(ctx, move || {
        Step::Committed(
            worktree::commit(&place.top(&root), &place.target, &message).and_then(|changed| {
                if !changed {
                    return Ok(None);
                }
                let patch = worktree::patch(&root, &place)?;
                Ok(Some(Recorded {
                    hash: worktree::head(&place.top(&root))?,
                    files: review::changed(&patch),
                    findings: guard::scan(&patch),
                }))
            }),
        )
    }));
}

/// What a frame's look at a task brought.
#[derive(Default)]
struct Polled {
    /// The agent's run ended with this usage.
    usage: Option<usage::Usage>,
    /// The checkout is ready: the agent can start.
    launch: bool,
    /// The work landed: the project's files changed, and the spec task is done.
    delivered: bool,
    source: Option<specs::TaskRef>,
    remove: bool,
}

fn poll_agent(task: &mut Task, root: &Path, dir: &Path, ctx: &Context, polled: &mut Polled) {
    let Some(turn) = &mut task.turn else {
        return;
    };
    let mut chunk = String::new();
    let result = execution::poll_job(&mut task.job, &mut chunk);
    agent::feed(turn, dir, &chunk);
    if turn.answered
        && let Some(job) = &mut task.job
    {
        job.close_input();
    }
    if task.ask.is_none() && !turn.asks.is_empty() {
        let mut ask = turn.asks.remove(0);
        ask.inspect(dir);
        task.ask = Some(ask);
    }
    let Some(result) = result else {
        return;
    };
    agent::finish_feed(turn, dir);
    task.ask = None;
    task.answer.clone_from(&turn.answer);
    task.worked += turn.started.elapsed().as_secs();
    if turn.thread.is_some() {
        task.thread.clone_from(&turn.thread);
    }
    if let Some(run) = turn.usage {
        task.cost += run.cost;
        polled.usage = Some(run);
    }
    if !result.success() && !task.stopping {
        task.error = Some(t!("tasks.error.agent_failed", result = result).into_owned());
    }
    turn.result = Some(result);
    commit_step(task, root, ctx);
}

fn poll_step(task: &mut Task, polled: &mut Polled) {
    let Some(step) = &task.step else {
        return;
    };
    let step = match step.try_recv() {
        Ok(step) => step,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => {
            task.step = None;
            task.state = State::Failed(t!("tasks.error.background_lost").into_owned());
            return;
        }
    };
    task.step = None;
    match step {
        Step::Prepared(Ok(place)) => {
            task.place = Some(place);
            polled.launch = true;
        }
        Step::Prepared(Err(error)) => task.state = State::Failed(error),
        Step::Committed(Ok(recorded)) => {
            task.settled = true;
            let changed = recorded.is_some();
            (task.commit, task.files, task.findings) = recorded
                .map_or_default(|recorded| (recorded.hash, recorded.files, recorded.findings));
            task.state = if changed {
                if task.stopping {
                    task.error = Some(t!("tasks.error.stopped_for_review").into_owned());
                }
                State::Review
            } else if task.stopping {
                State::Stopped
            } else {
                State::Failed(
                    task.error
                        .take()
                        .unwrap_or_else(|| t!("tasks.error.no_changes").into_owned()),
                )
            };
            task.stopping = false;
        }
        Step::Committed(Err(error)) => {
            task.stopping = false;
            task.settled = true;
            task.state = State::Failed(t!("tasks.error.commit", error = error).into_owned());
        }
        Step::Delivered(Ok(State::Conflicts(files))) => {
            task.state = State::Conflicts(files);
            task.error = None;
        }
        Step::Delivered(Ok(state)) => {
            task.place = None;
            task.state = state;
            task.error = None;
            polled.delivered = true;
            polled.source.clone_from(&task.source);
        }
        Step::Delivered(Err(error)) => {
            task.state = State::Review;
            task.error = Some(error);
        }
        Step::Aborted(result) => {
            task.state = State::Review;
            task.error = result
                .err()
                .map(|error| t!("tasks.error.abort_merge", error = error).into_owned());
        }
        Step::Discarded(Ok(())) => polled.remove = true,
        Step::Discarded(Err(error)) => {
            task.state = State::Stopped;
            task.error = Some(t!("tasks.error.remove_copy", error = error).into_owned());
        }
    }
}

/// What the person did with a task.
#[derive(Clone, Copy)]
pub enum Action {
    Stop,
    /// Off the list: a task that has no checkout.
    Remove,
    /// Open the changes in the diff view.
    Review,
    /// Open the changes of one file, by its place among the files.
    ReviewFile(usize),
    /// Merge or open the pull request, as the task's outcome says.
    Deliver,
    /// Take the checkout and the branch away with the work in them.
    Discard,
    /// Ask the agent for more in the same checkout and session.
    FollowUp,
    /// Back in the queue, from the start.
    Retry,
    Outcome(Outcome),
    Answer(permission::Answer),
    /// Open this file of the merge's conflicts, by its place among them.
    Resolve(usize),
    /// The conflicts are resolved: the merge goes on.
    ContinueMerge,
    /// Give the merge up; the task waits for review again.
    AbortMerge,
}

impl App {
    pub(super) fn tasks_limit(&self) -> usize {
        match self
            .workspace
            .as_ref()
            .map_or(0, |workspace| workspace.settings.tasks_parallel)
        {
            0 => DEFAULT_PARALLEL,
            limit => limit.min(MAX_PARALLEL),
        }
    }

    /// Follow every task, then start queued ones while there is room.
    pub(super) fn poll_tasks(&mut self, ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        let prefix = self.tasks.prefix.clone().unwrap_or_default();
        let mut index = 0;
        while index < self.tasks.tasks.len() {
            let mut polled = Polled::default();
            let task = &mut self.tasks.tasks[index];
            let before = task.state.clone();
            if let Some(place) = &task.place {
                let dir = place.top(&root).join(&prefix);
                poll_agent(task, &root, &dir, ctx, &mut polled);
            }
            if task.state == State::Stopped && task.place.is_some() && !task.settled {
                task.stopping = true;
                commit_step(task, &root, ctx);
            }
            poll_step(task, &mut polled);
            if task.state != before {
                self.tasks.dirty = true;
            }
            let id = task.id;
            self.after_poll(id, &polled, &root, ctx);
            if self.tasks.find(id).is_some() {
                index += 1;
            }
        }
        self.start_queued(&root, ctx);
        if self.tasks.dirty
            && let Err(error) = self.tasks.save(&root)
        {
            self.status = t!("tasks.status.save_failed", error = error).into_owned();
        }
    }

    fn after_poll(&mut self, id: u64, polled: &Polled, root: &Path, ctx: &Context) {
        if let Some(run) = polled.usage {
            match usage::record(root, &run) {
                Ok(total) => self.usage_today = total,
                Err(error) => {
                    self.status = t!("tasks.status.usage_save_failed", error = error).into_owned();
                }
            }
        }
        if polled.launch {
            self.launch_task(id, None, ctx);
        }
        if polled.delivered {
            if let Some(source) = &polled.source {
                self.mark_spec_task(source, true);
            }
            // The project's branch moved: open files, the tree and git catch up.
            let open: Vec<PathBuf> = self.tabs.iter().map(|tab| tab.relative.clone()).collect();
            self.git.reload.extend(open);
            self.git.wanted = true;
            if let Some(workspace) = &mut self.workspace {
                workspace.refresh(ctx);
            }
        }
        if polled.remove {
            self.tasks.tasks.retain(|task| task.id != id);
            self.tasks.dirty = true;
        }
    }

    fn start_queued(&mut self, root: &Path, ctx: &Context) {
        while self.tasks.busy() < self.tasks_limit() {
            let Some(index) = self
                .tasks
                .tasks
                .iter()
                .position(|task| task.state == State::Queued)
            else {
                self.tasks.notice = None;
                return;
            };
            let budget = self
                .workspace
                .as_ref()
                .map_or(0.0, |workspace| workspace.settings.agent_budget);
            if let Some(message) = usage::over_budget(&self.usage_today, budget) {
                self.tasks.notice = Some(message);
                return;
            }
            if self.tasks.prefix.is_none() {
                match worktree::prefix(root) {
                    Ok(prefix) => self.tasks.prefix = Some(prefix),
                    Err(error) => {
                        self.tasks.notice =
                            Some(t!("tasks.notice.needs_git", error = error).into_owned());
                        return;
                    }
                }
            }
            let task = &mut self.tasks.tasks[index];
            let title = task.title.clone();
            let base = root.to_path_buf();
            task.state = State::Preparing;
            task.error = None;
            task.step = Some(background(ctx, move || {
                let slug = worktree::slug(&title, |name| worktree::taken(&base, name));
                Step::Prepared(worktree::create(&base, &slug))
            }));
            self.tasks.dirty = true;
        }
    }

    /// Start the agent in the task's checkout: the task's request, or a follow-up in the
    /// same session.
    fn launch_task(&mut self, id: u64, follow_up: Option<String>, ctx: &Context) {
        let Some(workspace) = &self.workspace else {
            return;
        };
        let root = workspace.root().to_path_buf();
        let engine = agent::choose(&workspace.settings.agent);
        let trust = workspace.trust.clone();
        let map = self
            .views
            .map
            .as_ref()
            .filter(|map| !map.modules.is_empty())
            .map(|map| map::agent_context(map, self.views.map_behind));
        let prefix = self.tasks.prefix.clone().unwrap_or_default();
        let Some(task) = self.tasks.find_mut(id) else {
            return;
        };
        let engine = match engine {
            Ok(engine) => engine,
            Err(error) => {
                task.state = State::Failed(error);
                return;
            }
        };
        let Some(dir) = task
            .place
            .as_ref()
            .map(|place| place.top(&root).join(&prefix))
        else {
            return;
        };
        let resume = follow_up.as_ref().and(task.thread.clone());
        let (label, request) = match follow_up {
            Some(text) => (
                text.clone(),
                agent::execute_prompt(&format!(
                    "Follow-up to the task \"{}\": {text}\n\n{WORKTREE_NOTE}",
                    task.title
                )),
            ),
            None => (task.title.clone(), task.request.clone()),
        };
        let request = match (&map, resume.is_none()) {
            (Some(map), true) => format!("{map}\n\n---\n\n{request}"),
            _ => request,
        };
        let command = agent::command(engine, Access::Execute, &dir, resume.as_deref(), &trust);
        task.turn = Some(AgentTurn::new(
            label,
            agent::Purpose::Execute,
            engine.name(),
            Access::Execute,
        ));
        task.job = Some(match engine {
            Engine::Claude => {
                workspace::converse(command, images::user_message(&request, &[]), ctx)
            }
            Engine::Codex => workspace::ask(command, request, ctx),
        });
        task.state = State::Working;
        task.reviewed = false;
        task.seen.clear();
        task.error = None;
        self.tasks.dirty = true;
    }

    /// Put the tasks on the board; they start as places free up.
    pub(super) fn queue_tasks(&mut self, tasks: Vec<(String, String, Option<specs::TaskRef>)>) {
        let mut added = 0;
        for (title, request, source) in tasks {
            if source.as_ref().is_some_and(|source| self.tasks.has(source)) {
                continue;
            }
            self.tasks.add(&title, request, source);
            added += 1;
        }
        self.status = t!("tasks.status.queued", count = added).into_owned();
    }

    pub(super) fn task_action(&mut self, id: u64, action: Action, ctx: &Context) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root().to_path_buf()) else {
            return;
        };
        self.tasks.dirty = true;
        match action {
            Action::Review => self.review_task(id, None, &root),
            Action::ReviewFile(index) => self.review_task(id, Some(index), &root),
            Action::FollowUp => {
                let Some(task) = self.tasks.find_mut(id) else {
                    return;
                };
                let text = std::mem::take(&mut task.follow_up);
                if !text.trim().is_empty() {
                    self.launch_task(id, Some(text), ctx);
                }
            }
            Action::Answer(answer) => self.answer_task(id, answer),
            Action::Resolve(index) => {
                let file = self
                    .tasks
                    .find(id)
                    .and_then(|task| match (&task.place, &task.state) {
                        (Some(place), State::Conflicts(files)) => files
                            .get(index)
                            .map(|file| (place.top(&root), PathBuf::from(file))),
                        _ => None,
                    });
                if let Some((top, file)) = file {
                    self.open_conflict_in(&top, &file, Some(id));
                }
            }
            Action::Remove => self
                .tasks
                .tasks
                .retain(|task| task.id != id || task.place.is_some() || task.state.running()),
            action => {
                let Some(task) = self.tasks.find_mut(id) else {
                    return;
                };
                if let Some(message) = change_task(task, action, &root, ctx) {
                    self.status = message;
                }
            }
        }
    }

    /// Shows the changes of a task, of one file or of all, which is what a review takes.
    fn review_task(&mut self, id: u64, file: Option<usize>, root: &Path) {
        let Some(task) = self.tasks.find_mut(id) else {
            return;
        };
        let Some(place) = &task.place else {
            return;
        };
        match worktree::patch(root, place) {
            Ok(patch) => {
                let file = file.and_then(|index| task.files.get(index));
                let file = file.map(|file| file.path.clone());
                let one = file
                    .as_ref()
                    .and_then(|path| review::patch_of(&patch, path));
                if let (Some(path), Some(_)) = (&file, one) {
                    task.see(path);
                } else {
                    task.reviewed = true;
                    task.seen
                        .extend(task.files.iter().map(|file| file.path.clone()));
                }
                let title = t!("tasks.review.diff_title", title = task.title).into_owned();
                let shown = git::patch_diff(&title, one.unwrap_or(&patch));
                self.set_diff(shown);
                self.show_tool(tools::Tool::Diff);
            }
            Err(error) => task.error = Some(error),
        }
    }

    /// A file of a task's merge is resolved: the card lists what is left.
    pub(super) fn task_file_resolved(&mut self, id: u64, top: &Path, path: &Path) {
        let Some(task) = self.tasks.find_mut(id) else {
            return;
        };
        let left = worktree::conflicted(top);
        self.status = if left.is_empty() {
            t!("tasks.conflicts.all_resolved", file = crate::name(path)).into_owned()
        } else {
            let remaining = crate::i18n::plural("tasks.conflicts.files_left", left.len());
            t!(
                "tasks.conflicts.some_left",
                file = crate::name(path),
                left = remaining
            )
            .into_owned()
        };
        task.state = State::Conflicts(left);
        self.tasks.dirty = true;
    }

    fn answer_task(&mut self, id: u64, answer: permission::Answer) {
        let Some(task) = self.tasks.find_mut(id) else {
            return;
        };
        let Some(ask) = task.ask.take() else {
            return;
        };
        let sent = task
            .job
            .as_ref()
            .is_some_and(|job| job.send(ask.reply(answer)));
        if !sent {
            task.error = Some(t!("tasks.error.agent_not_waiting").into_owned());
        }
        if answer == permission::Answer::Always {
            self.remember_rules(&ask.rules);
        }
    }
}

/// The actions that change only the task; a message for the status bar.
fn change_task(task: &mut Task, action: Action, root: &Path, ctx: &Context) -> Option<String> {
    match action {
        Action::Stop if task.state == State::Working => {
            // Dropping the job stops the agent; what it did so far is kept as a commit.
            task.worked = task.time().as_secs();
            task.job = None;
            task.ask = None;
            task.stopping = true;
            commit_step(task, root, ctx);
        }
        Action::Stop if task.state == State::Queued => task.state = State::Stopped,
        Action::Retry if task.place.is_none() && !task.state.running() => {
            task.state = State::Queued;
            task.error = None;
        }
        Action::Outcome(outcome) if !task.state.running() => task.outcome = outcome,
        Action::Deliver if task.state == State::Review => {
            if !task.reviewed {
                return Some(t!("tasks.error.review_first").into_owned());
            }
            let place = task.place.clone()?;
            let root = root.to_path_buf();
            let title = subject(&task.title);
            let outcome = task.outcome;
            task.state = State::Delivering;
            task.error = None;
            task.step = Some(background(ctx, move || {
                Step::Delivered(deliver(&root, &place, outcome, &title))
            }));
        }
        Action::ContinueMerge if matches!(task.state, State::Conflicts(_)) => {
            let place = task.place.clone()?;
            let root = root.to_path_buf();
            task.state = State::Delivering;
            task.error = None;
            task.step = Some(background(ctx, move || {
                Step::Delivered(finish_merge(
                    &root,
                    &place,
                    worktree::continue_merge(&root, &place),
                ))
            }));
        }
        Action::AbortMerge if matches!(task.state, State::Conflicts(_)) => {
            let place = task.place.clone()?;
            let root = root.to_path_buf();
            task.state = State::Delivering;
            task.step = Some(background(ctx, move || {
                Step::Aborted(worktree::abort_merge(&root, &place))
            }));
        }
        Action::Discard if !task.state.running() => {
            if matches!(task.state, State::Conflicts(_))
                && let Some(place) = &task.place
            {
                // The checkout goes anyway; a rebase in it would only stop the removal.
                let _ = worktree::abort_merge(root, place);
            }
            let place = task.place.clone()?;
            let root = root.to_path_buf();
            task.state = State::Discarding;
            task.step = Some(background(ctx, move || {
                Step::Discarded(worktree::remove(&root, &place, false))
            }));
        }
        _ => {}
    }
    None
}

/// A merge that went through takes the checkout away; one that stopped on conflicts
/// keeps it for the person.
fn finish_merge(
    root: &Path,
    place: &Place,
    merged: Result<worktree::Merge, String>,
) -> Result<State, String> {
    match merged? {
        worktree::Merge::Done => {
            worktree::remove(root, place, false)?;
            Ok(State::Merged)
        }
        worktree::Merge::Conflicts(files) => Ok(State::Conflicts(files)),
    }
}

fn deliver(root: &Path, place: &Place, outcome: Outcome, title: &str) -> Result<State, String> {
    match outcome {
        Outcome::Merge => finish_merge(root, place, worktree::merge(root, place)),
        Outcome::PullRequest => {
            let address = worktree::propose(root, place, title)?;
            // The branch stays for the pull request; the checkout is no longer needed.
            worktree::remove(root, place, true)?;
            Ok(State::Proposed(address))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_lists_lose_their_bullets_and_numbers() {
        let list = "- Dodaj model\n* Popraw sumę\n\n1. Testy rabatu\n2) Dokumentacja\n- [ ] Z pola\n2024 rok w tytule\n";
        assert_eq!(
            parse_list(list),
            [
                "Dodaj model",
                "Popraw sumę",
                "Testy rabatu",
                "Dokumentacja",
                "Z pola",
                "2024 rok w tytule"
            ]
        );
    }

    #[test]
    fn the_board_keeps_tasks_and_stops_the_running_ones() -> Result<(), String> {
        let dir = tempfile::tempdir().map_err(|error| error.to_string())?;
        std::fs::create_dir(dir.path().join(".neruvik")).map_err(|error| error.to_string())?;
        let mut board = Board::default();
        board.add("Pierwsze", request("Pierwsze"), None);
        board.outcome = Outcome::PullRequest;
        board.add("Drugie", request("Drugie"), None);
        board.tasks[0].state = State::Working;
        board.save(dir.path())?;
        let loaded = Board::load(dir.path());
        assert_eq!(loaded.tasks.len(), 2);
        assert_eq!(loaded.tasks[0].state, State::Stopped);
        assert_eq!(loaded.tasks[1].outcome, Outcome::PullRequest);
        assert_eq!(loaded.next, 2);
        Ok(())
    }

    #[test]
    fn a_merge_that_clashes_is_resolved_on_the_card_and_lands() -> Result<(), String> {
        use std::time::{Duration, Instant};
        let dir = worktree::tests::repository().map_err(|e| e.to_string())?;
        let root = dir.path();
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        let place = worktree::create(root, "readme")?;
        std::fs::write(place.top(root).join("README.md"), "task\n").map_err(|e| e.to_string())?;
        worktree::commit(&place.top(root), "main", "Task")?;
        // Meanwhile the project moved on the same line.
        std::fs::write(root.join("README.md"), "main\n").map_err(|e| e.to_string())?;
        crate::git::run(
            {
                let mut command = crate::git::git(root);
                command.args(["commit", "-qam", "main"]);
                command
            },
            &[],
        )?;
        app.tasks.add("Readme", request("Readme"), None);
        let id = app.tasks.tasks[0].id;
        let task = app.tasks.find_mut(id).ok_or("no task")?;
        task.place = Some(place);
        task.state = State::Review;
        task.reviewed = true;
        let settle = |app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(30);
            while app.tasks.find(id).is_some_and(|task| task.state.running())
                && Instant::now() < deadline
            {
                app.poll_tasks(&ctx);
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        app.task_action(id, Action::Deliver, &ctx);
        settle(&mut app);
        let state = app.tasks.find(id).map(|task| task.state.clone());
        assert_eq!(state, Some(State::Conflicts(vec!["README.md".into()])));
        app.task_action(id, Action::Resolve(0), &ctx);
        app.conflict
            .as_mut()
            .ok_or("no conflict view")?
            .resolve_with_both();
        app.save_conflict();
        let state = app.tasks.find(id).map(|task| task.state.clone());
        assert_eq!(state, Some(State::Conflicts(Vec::new())), "{}", app.status);
        app.task_action(id, Action::ContinueMerge, &ctx);
        settle(&mut app);
        let task = app.tasks.find(id).ok_or("no task")?;
        assert_eq!(task.state, State::Merged, "{:?}", task.error);
        // In a rebase "theirs" is the task's side, put onto the project's.
        assert_eq!(
            std::fs::read_to_string(root.join("README.md")).map_err(|e| e.to_string())?,
            "task\nmain\n"
        );
        Ok(())
    }

    #[test]
    fn a_review_is_done_with_the_last_file() {
        let file = |path: &str| Changed {
            path: path.into(),
            ..Changed::default()
        };
        let mut task = Task {
            files: vec![file("a.rs"), file("b.rs")],
            state: State::Review,
            ..Task::default()
        };
        task.see("a.rs");
        assert!(!task.reviewed);
        task.see("b.rs");
        assert!(task.reviewed);
    }

    #[test]
    fn what_needs_the_person_is_apart_from_what_goes_on() {
        let group = |state| {
            Task {
                state,
                ..Task::default()
            }
            .group()
        };
        for waits in [
            State::Review,
            State::Conflicts(Vec::new()),
            State::Failed(String::new()),
            State::Stopped,
        ] {
            assert_eq!(group(waits), Group::Waiting);
        }
        for works in [State::Preparing, State::Working, State::Delivering] {
            assert_eq!(group(works), Group::Working);
        }
        assert_eq!(group(State::Queued), Group::Queued);
        assert_eq!(group(State::Proposed("PR".into())), Group::Delivered);
    }

    #[test]
    fn subjects_are_one_short_line() {
        assert_eq!(subject("Tytuł\ndruga linia"), "Tytuł");
        assert_eq!(subject(&"a".repeat(300)).len(), SUBJECT);
    }
}

#[cfg(test)]
mod live {
    use super::*;
    use std::time::{Duration, Instant};

    fn wait(app: &mut App, ctx: &Context, done: impl Fn(&Board) -> bool) -> usize {
        let deadline = Instant::now() + Duration::from_secs(400);
        let mut most = 0;
        while !done(&app.tasks) && Instant::now() < deadline {
            app.poll_tasks(ctx);
            most = most.max(app.tasks.busy());
            let asking: Vec<u64> = app
                .tasks
                .tasks
                .iter()
                .filter(|task| task.ask.is_some())
                .map(|task| task.id)
                .collect();
            for id in asking {
                app.task_action(id, Action::Answer(permission::Answer::Allow), ctx);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        most
    }

    #[test]
    #[ignore = "uruchamia zainstalowanego agenta claude"]
    fn two_tasks_work_side_by_side_and_merge_after_review() -> Result<(), String> {
        let dir = worktree::tests::repository().map_err(|error| error.to_string())?;
        let root = dir.path();
        let ctx = Context::default();
        let mut app = App::new(&ctx, None);
        app.recent_path = None;
        app.open_project(root, &ctx);
        app.queue_tasks(
            [("a.txt", "A"), ("b.txt", "B")]
                .into_iter()
                .map(|(file, text)| {
                    let title = format!("Utwórz plik {file} z jedną linią: {text}");
                    let request = request(&title);
                    (title, request, None)
                })
                .collect(),
        );
        let most = wait(&mut app, &ctx, |board| {
            board.tasks.iter().all(|task| {
                !matches!(
                    task.state,
                    State::Queued | State::Preparing | State::Working | State::Committing
                )
            })
        });
        for task in &app.tasks.tasks {
            println!(
                "{} {:?} {:?}: {}",
                task.title, task.state, task.error, task.answer
            );
        }
        assert_eq!(most, 2, "both agents worked at once");
        assert!(
            app.tasks
                .tasks
                .iter()
                .all(|task| task.state == State::Review)
        );
        assert!(!root.join("a.txt").exists(), "nothing lands before review");
        let ids: Vec<u64> = app.tasks.tasks.iter().map(|task| task.id).collect();
        for &id in &ids {
            app.task_action(id, Action::Deliver, &ctx);
            assert_eq!(
                app.tasks.find(id).map(|task| task.state.clone()),
                Some(State::Review)
            );
            app.task_action(id, Action::Review, &ctx);
            app.task_action(id, Action::Deliver, &ctx);
        }
        wait(&mut app, &ctx, |board| {
            board.tasks.iter().all(|task| !task.state.running())
        });
        for task in &app.tasks.tasks {
            assert_eq!(
                task.state,
                State::Merged,
                "{}: {:?}",
                task.title,
                task.error
            );
        }
        assert!(root.join("a.txt").exists() && root.join("b.txt").exists());
        let worktrees = std::fs::read_dir(root.join(worktree::DIR))
            .map_err(|error| error.to_string())?
            .count();
        assert_eq!(worktrees, 0);
        assert!(
            Board::load(root)
                .tasks
                .iter()
                .all(|task| task.state == State::Merged)
        );
        Ok(())
    }
}
