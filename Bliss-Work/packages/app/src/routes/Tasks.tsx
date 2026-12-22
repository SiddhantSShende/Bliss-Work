import { useEffect, useState } from "react";
import { useParams, NavLink } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { Plus, Download, Folder } from "lucide-react";
import { Button, EmptyState, Spinner } from "@taskboard/ui";
import { type ProjectDTO, type UserDTO } from "@taskboard/shared";
import { AvailablePeople } from "../features/AvailablePeople";
import { CreateTaskDialog } from "../features/CreateTaskDialog";
import { ExportTasksDialog } from "../features/ExportTasksDialog";
import { useFeature } from "../lib/featureControl/FeatureControlProvider";
import { MyTasksBoard } from "../features/MyTasksBoard";
import { useMySentTasks } from "../features/useMySentTasks";
import { TASK_CARD_GRID } from "../features/taskCardLayout";
import { useProjects } from "../features/useProjects";
import { ProjectCard } from "../features/ProjectCard";
import { AssignedBucket, ProjectAssignedTasks } from "./TasksAssignedBucket";

export { ProjectAssignedTasks };

// Bucket switcher shown only on phones (the TasksList side pane is hidden < md).
// Keep this order in lockstep with CATS in TasksList.
const BUCKET_VIEWS = ["allocated", "available", "mine", "completed", "left", "ignored", "missed"] as const;

export function Tasks() {
  const { t } = useTranslation("tasks");
  const { view = "allocated" } = useParams();
  const projects = useProjects();
  // Same server-authoritative split TasksList uses for the desktop sidebar —
  // see the comment there.
  const activeProjects = projects.data?.filter((p) => p.status === "ACTIVE") ?? [];
  const completedProjects = projects.data?.filter((p) => p.status === "COMPLETED") ?? [];
  const [createOpen, setCreateOpen] = useState(false);
  const [exportOpen, setExportOpen] = useState(false);
  const exportEnabled = useFeature("feature.tasks.export");
  const [preselect, setPreselect] = useState<UserDTO[]>([]);
  // Which card grid the Completed category shows — completed tasks (default)
  // or completed projects. Local state, not a route param: it's a display
  // toggle within one category, not a destination worth bookmarking, and
  // resetting it on leaving "completed" keeps a later visit starting on tasks.
  const [completedView, setCompletedView] = useState<"tasks" | "projects">("tasks");
  useEffect(() => {
    if (view !== "completed") setCompletedView("tasks");
  }, [view]);
  const showCompletedProjects = view === "completed" && completedView === "projects";
  // Completing a project invalidates the cache of the person who completed it
  // only; every other member's cached list (60 s staleTime) still has it as
  // ACTIVE. Opening Completed Projects asks the server again, so a member sees
  // a project the moment it is completed rather than up to a minute later.
  const refetchProjects = projects.refetch;
  useEffect(() => {
    if (showCompletedProjects) void refetchProjects();
  }, [showCompletedProjects, refetchProjects]);

  // CreateTaskDialog seeds its assignee set from `preselect` in an effect keyed
  // on `open` alone, so the preselect must be committed in the SAME render pass
  // that opens it — calling both setters synchronously here guarantees that
  // under React 18 automatic batching.
  const openCreate = (users: UserDTO[] = []) => {
    setPreselect(users);
    setCreateOpen(true);
  };

  const titleByView: Record<string, string> = {
    mine: t("tasksPage.titles.mine"),
    allocated: t("tasksPage.titles.allocated"),
    available: t("tasksPage.titles.available"),
    completed: t("tasksPage.titles.completed"),
    left: t("tasksPage.titles.left"),
    ignored: t("tasksPage.titles.ignored"),
    missed: t("tasksPage.titles.missed"),
  };
  const bucketLabel: Record<(typeof BUCKET_VIEWS)[number], string> = {
    allocated: t("tasksPage.buckets.allocated"),
    available: t("tasksPage.buckets.available"),
    mine: t("tasksPage.buckets.mine"),
    completed: t("tasksPage.buckets.completed"),
    left: t("tasksPage.buckets.left"),
    ignored: t("tasksPage.buckets.ignored"),
    missed: t("tasksPage.buckets.missed"),
  };

  return (
    <div className="flex h-full flex-col">
      <header className="flex items-center justify-between border-b border-border/60 px-4 py-3 sm:px-5">
        <div className="flex min-w-0 items-center gap-2">
          <h1 className="text-base font-semibold tracking-tight text-fg">
            {showCompletedProjects ? t("tasksPage.titles.completedProjects") : (titleByView[view] ?? t("tasksPage.titles.default"))}
          </h1>
          {view === "mine" && <MyTasksCount />}
        </div>
        <div className="flex items-center gap-2">
          {view === "completed" && (
            <div className="flex items-center rounded-pill bg-surface-2 p-0.5 text-xs font-semibold">
              <button
                type="button"
                onClick={() => setCompletedView("tasks")}
                className={`rounded-pill px-3 py-1.5 transition-colors ${
                  completedView === "tasks"
                    ? "bg-gradient-to-br from-brand-from via-brand-mid to-brand-to text-accent-fg"
                    : "text-muted hover:text-fg"
                }`}
              >
                {t("tasksPage.completedToggle.tasks")}
              </button>
              <button
                type="button"
                onClick={() => setCompletedView("projects")}
                className={`rounded-pill px-3 py-1.5 transition-colors ${
                  completedView === "projects"
                    ? "bg-gradient-to-br from-brand-from via-brand-mid to-brand-to text-accent-fg"
                    : "text-muted hover:text-fg"
                }`}
              >
                {t("tasksPage.completedToggle.projects")}
              </button>
            </div>
          )}
          {/* Export emits task rows — nothing to export from a people roster or a project grid. */}
          {exportEnabled && view !== "available" && !showCompletedProjects && (
            <Button variant="ghost" size="sm" onClick={() => setExportOpen(true)} title={t("tasksPage.export.title")}>
              <Download size={15} /> {t("tasksPage.export.button")}
            </Button>
          )}
          {/* New Task creates a task, not a project — hide it on the projects grid. */}
          {!showCompletedProjects && (
            <Button size="sm" onClick={() => openCreate()}><Plus size={15} /> {t("tasksPage.newTask")}</Button>
          )}
        </div>
      </header>
      {exportEnabled && <ExportTasksDialog open={exportOpen} onClose={() => setExportOpen(false)} />}
      {activeProjects.length > 0 && (
        <div className="flex gap-2 overflow-x-auto border-b border-border/60 px-3 py-2 md:hidden">
          {activeProjects.map((project) => (
            <NavLink
              key={project.id}
              to={`/app/tasks/projects/${project.id}`}
              className={({ isActive }) =>
                `max-w-52 shrink-0 truncate rounded-pill px-3 py-1.5 text-sm font-medium transition-colors ${
                  isActive
                    ? "bg-gradient-to-br from-brand-from via-brand-mid to-brand-to text-accent-fg"
                    : "bg-surface-2 text-muted hover:text-fg"
                }`
              }
            >
              {project.name}
            </NavLink>
          ))}
        </div>
      )}
      <div className="flex gap-2 overflow-x-auto border-b border-border/60 px-3 py-2 md:hidden">
        {BUCKET_VIEWS.map((bucketView) => (
          <NavLink
            key={bucketView}
            to={`/app/tasks/${bucketView}`}
            className={({ isActive }) =>
              `shrink-0 rounded-pill px-3 py-1.5 text-sm font-medium transition-colors ${
                isActive
                  ? "bg-gradient-to-br from-brand-from via-brand-mid to-brand-to text-accent-fg"
                  : "bg-surface-2 text-muted hover:text-fg"
              }`
            }

          >
            {bucketLabel[bucketView]}
          </NavLink>
        ))}
      </div>
      <div className="min-h-0 flex-1 overflow-auto p-4 sm:p-5">
        {view === "mine" ? <MyTasksBoard />
          : view === "available" ? <AvailablePeople onAssign={(u) => openCreate([u])} />
            : showCompletedProjects ? (
              <CompletedProjectsGrid
                projects={completedProjects}
                isLoading={projects.isLoading}
                isError={projects.isError}
                onRetry={() => projects.refetch()}
              />
            )
              : <AssignedBucket view={view} />}
      </div>
      <CreateTaskDialog open={createOpen} onClose={() => setCreateOpen(false)} preselect={preselect} />
    </div>
  );
}

/** How many sent tasks are loaded; "N+" while older pages remain on the server. */
function MyTasksCount() {
  const { t } = useTranslation("tasks");
  const { sent, tasks } = useMySentTasks();
  if (!sent.data) return null;
  return (
    <span className="rounded-pill bg-surface-2 px-2 py-0.5 text-xs font-medium text-muted">
      {sent.hasNextPage ? t("tasksPage.countMore", { count: tasks.length }) : t("tasksPage.count", { count: tasks.length })}
    </span>
  );
}

function CompletedProjectsGrid({
  projects,
  isLoading,
  isError,
  onRetry,
}: {
  projects: ProjectDTO[];
  isLoading: boolean;
  isError: boolean;
  onRetry: () => void;
}) {
  const { t } = useTranslation("tasks");

  if (isLoading) {
    return (
      <div className="flex justify-center p-6">
        <Spinner />
      </div>
    );
  }
  if (isError) {
    return (
      <div className="space-y-2">
        <EmptyState icon={<Folder size={22} />} title={t("projects.unavailable")} hint="" />
        <div className="flex justify-center">
          <Button variant="subtle" size="sm" onClick={onRetry}>
            {t("tasksPage.completedToggle.retry")}
          </Button>
        </div>
      </div>
    );
  }
  if (projects.length === 0) {
    return (
      <EmptyState
        icon={<Folder size={24} />}
        title={t("tasksPage.completedToggle.empty.title")}
        hint={t("tasksPage.completedToggle.empty.hint")}
      />
    );
  }

  return (
    <div className={TASK_CARD_GRID}>
      {projects.map((project) => (
        <ProjectCard key={project.id} project={project} />
      ))}
    </div>
  );
}

