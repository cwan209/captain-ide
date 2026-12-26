//! The task domains (L4a) built and added to a daemon in one place, so startup and tests share it.

use std::sync::Arc;

use super::absent::AbsentNotices;
use super::asks::Asks;
use super::code::Code;
use super::code_comments::CodeComments;
use super::git::integration::Integration;
use super::git::ship::ShipTrees;
use super::git::worktrees::{IntegrationMode, WorktreeDeps, Worktrees};
use super::lessons::LessonBook;
use super::limits::Limiter;
use super::new_repo::NewRepos;
use super::plans::reshape::Settings as ReshapeSettings;
use super::plans::{CommentRouting, PlanCheck, PlanReviews, Reshape};
use super::policies::{ReplyStylePolicy, TypedInputNotes};
use super::report::Report;
use super::scheduler::{
    FinishedTasks, LeaderQuestions, Leaders, Measured, Scheduler, SchedulerConfig, Watchdog,
    WorkerHandover,
};
use super::system::AgentLimits;
use super::tasks::Tasks;
use super::trials::TrialPicks;
use super::trials::Trials;
use super::verify::Verify;
use super::wiki::Wiki;
use super::workspace_config::{self, PullRequestMode};
use crate::domain::Domain;
use crate::runtime::Runtime;
use crate::store::Store;

/// Handles other domains (runs, captain, subscriptions) and startup use.
#[derive(Debug, Clone)]
pub struct TaskDomains {
    pub worktrees: Arc<Worktrees>,
    pub asks: Arc<Asks>,
    pub tasks: Arc<Tasks>,
    pub limits: Arc<Limiter>,
    pub integration: Arc<Integration>,
    pub ship: Arc<ShipTrees>,
    pub comments: Arc<CommentRouting>,
    pub reviews: Arc<PlanReviews>,
    pub check: Arc<PlanCheck>,
    pub reshape: Arc<Reshape>,
    pub verify: Arc<Verify>,
    pub scheduler: Arc<Scheduler>,
    pub watchdog: Arc<Watchdog>,
    pub finished: Arc<FinishedTasks>,
    pub measured: Arc<Measured>,
    pub leader_questions: Arc<LeaderQuestions>,
    pub worker_handover: Arc<WorkerHandover>,
    pub code: Arc<Code>,
    pub code_comments: Arc<CodeComments>,
    pub reply_style: Arc<ReplyStylePolicy>,
    pub trial_picks: Arc<TrialPicks>,
    pub trials: Arc<Trials>,
    pub typed_input: Arc<TypedInputNotes>,
    pub report: Arc<Report>,
    pub wiki: Arc<Wiki>,
    pub lessons: Arc<LessonBook>,
    pub new_repos: Arc<NewRepos>,
    pub absent: Arc<AbsentNotices>,
}

impl TaskDomains {
    #[must_use]
    pub fn build(rt: &Arc<Runtime>, store: &Arc<Store>, limits: AgentLimits) -> Self {
        let worktrees = build_worktrees(rt, store);
        let asks = Asks::new(Arc::clone(rt), Arc::clone(store));
        let limits = Arc::new(Limiter::new(limits, rt.clock.clone()));
        let tasks = Tasks::new(
            Arc::clone(rt),
            Arc::clone(store),
            Arc::clone(&worktrees),
            Arc::clone(&limits),
        );
        let integration = Integration::new(
            Arc::clone(rt),
            Arc::clone(store),
            &worktrees,
            Arc::clone(&asks),
        );
        let ship = ShipTrees::new(Arc::clone(rt), Arc::clone(store), Arc::clone(&worktrees));
        let comments = CommentRouting::new(Arc::clone(rt), Arc::clone(store), Arc::clone(&asks));
        let reviews = PlanReviews::new(Arc::clone(rt), Arc::clone(store), Arc::clone(&comments));
        let check = PlanCheck::new(
            Arc::clone(rt),
            Arc::clone(store),
            Arc::clone(&worktrees),
            Arc::clone(&reviews),
        );
        let reshape = Reshape::new(
            Arc::clone(rt),
            Arc::clone(store),
            Arc::clone(&check),
            ReshapeSettings::from_config(rt),
        );
        let verify = Verify::new(
            Arc::clone(rt),
            Arc::clone(store),
            Arc::clone(&worktrees),
            Arc::clone(&asks),
        );
        let leaders = Arc::new(Leaders::new(
            Arc::clone(rt),
            Arc::clone(store),
            verify.auto().then(|| Arc::clone(&verify)),
        ));
        let scheduler = Scheduler::new(
            Arc::clone(rt),
            Arc::clone(store),
            leaders,
            Some(Arc::clone(&worktrees)),
            SchedulerConfig::from(&rt.config),
        );
        let watchdog = Watchdog::new(
            Arc::clone(rt),
            Arc::clone(store),
            Arc::clone(&scheduler),
            Arc::clone(&verify),
        );
        let leader_questions = LeaderQuestions::new(Arc::clone(rt), Arc::clone(store));
        let worker_handover = WorkerHandover::new(Arc::clone(rt), Arc::clone(store));
        let code = Code::new(Arc::clone(store), Arc::clone(&worktrees));
        let code_comments = CodeComments::new(Arc::clone(rt), Arc::clone(store));
        let reply_style = ReplyStylePolicy::new(Arc::clone(rt), Arc::clone(store));
        let trial_picks = TrialPicks::new(
            Arc::clone(rt),
            Arc::clone(store),
            Arc::clone(&worktrees),
            Arc::clone(&code),
        );
        let trials = Trials::new(Arc::clone(rt), Arc::clone(store), Arc::clone(&worktrees));
        let typed_input =
            TypedInputNotes::new(Arc::clone(rt), Arc::clone(store), Arc::clone(&verify));
        let report = Report::new(Arc::clone(rt), Arc::clone(store));
        connect(&verify, &trials, &trial_picks, &report);
        Self {
            new_repos: NewRepos::new(Arc::clone(rt), Arc::clone(store), Arc::clone(&worktrees)),
            lessons: LessonBook::new(rt, store, &worktrees, &report),
            measured: Measured::new(rt, store, &worktrees),
            worktrees,
            asks,
            tasks,
            limits,
            integration,
            ship,
            comments,
            reviews,
            check,
            reshape,
            verify,
            scheduler,
            watchdog,
            finished: FinishedTasks::new(Arc::clone(rt), Arc::clone(store)),
            leader_questions,
            worker_handover,
            code,
            code_comments,
            reply_style,
            trial_picks,
            trials,
            typed_input,
            report,
            wiki: Wiki::new(Arc::clone(store)),
            absent: AbsentNotices::new(Arc::clone(rt), Arc::clone(store)),
        }
    }

    /// Every domain of this line, in start order.
    #[must_use]
    pub fn domains(&self) -> Vec<Arc<dyn Domain>> {
        vec![
            Arc::clone(&self.asks) as Arc<dyn Domain>,
            Arc::clone(&self.tasks) as Arc<dyn Domain>,
            Arc::clone(&self.integration) as Arc<dyn Domain>,
            Arc::clone(&self.ship) as Arc<dyn Domain>,
            Arc::clone(&self.comments) as Arc<dyn Domain>,
            Arc::clone(&self.reviews) as Arc<dyn Domain>,
            Arc::clone(&self.check) as Arc<dyn Domain>,
            Arc::clone(&self.reshape) as Arc<dyn Domain>,
            Arc::clone(&self.verify) as Arc<dyn Domain>,
            // Finishes a pick cut off by a stop: its task must be done, or todo, before the scheduler looks.
            Arc::clone(&self.trial_picks) as Arc<dyn Domain>,
            Arc::clone(&self.scheduler) as Arc<dyn Domain>,
            Arc::clone(&self.watchdog) as Arc<dyn Domain>,
            Arc::clone(&self.finished) as Arc<dyn Domain>,
            Arc::clone(&self.measured) as Arc<dyn Domain>,
            Arc::clone(&self.leader_questions) as Arc<dyn Domain>,
            Arc::clone(&self.worker_handover) as Arc<dyn Domain>,
            Arc::clone(&self.code) as Arc<dyn Domain>,
            Arc::clone(&self.code_comments) as Arc<dyn Domain>,
            Arc::clone(&self.reply_style) as Arc<dyn Domain>,
            Arc::clone(&self.trials) as Arc<dyn Domain>,
            Arc::clone(&self.typed_input) as Arc<dyn Domain>,
            Arc::clone(&self.report) as Arc<dyn Domain>,
            Arc::clone(&self.wiki) as Arc<dyn Domain>,
            Arc::clone(&self.lessons) as Arc<dyn Domain>,
            Arc::new(super::agents::Agents::default()),
            Arc::clone(&self.new_repos) as Arc<dyn Domain>,
            Arc::clone(&self.absent) as Arc<dyn Domain>,
        ]
    }
}

/// A trial's verifiers answer to the trial, a pick may need a check of its own, and a variant cut
/// before its bill is priced from its session log.
fn connect(verify: &Arc<Verify>, trials: &Arc<Trials>, picks: &TrialPicks, report: &Arc<Report>) {
    verify.plug_trials(Arc::clone(trials));
    trials.plug_report(Arc::clone(report));
    picks.plug_verify(Arc::clone(verify));
}

/// Worktrees with their trust revoker, integration mode and per-repo setup read from config.
fn build_worktrees(rt: &Arc<Runtime>, store: &Arc<Store>) -> Arc<Worktrees> {
    let home = rt.config.home.clone();
    let worktrees = Worktrees::new(WorktreeDeps {
        store: Arc::clone(store),
        workspace: workspace_config::workspace(&rt.config),
        worktrees_dir: rt.config.worktrees_dir.clone(),
        git_env: None,
        on_removed: crate::supervisor::trust::trust_revoker(
            crate::supervisor::trust::claude_config_home(|k| rt.config.var(k)),
            rt.config.worktrees_dir.clone(),
            rt.config.backups_dir.clone(),
        ),
        integration: Some(Arc::new(move || {
            let git = workspace_config::load(&home).git;
            // `off` opens no PRs: each subtask's work would stay on a branch of its own.
            if git.pull_request == Some(PullRequestMode::Off) {
                return IntegrationMode::Tree;
            }
            git.integration.unwrap_or_default()
        })),
    });
    {
        let home = rt.config.home.clone();
        let ws = workspace_config::workspace(&rt.config);
        worktrees.set_setup(Arc::new(move |repo| {
            workspace_config::setup_for(&workspace_config::load(&home).setup, &ws, repo)
        }));
    }
    worktrees
}
