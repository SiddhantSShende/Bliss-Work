import { actionsFor, type StickyTaskDTO } from "@taskboard/shared";
import { mainT } from "./i18n";

/**
 * StickyManager's own copy of the latest actionable task list. Holds ALL
 * tasks the server reported (so taskCount()/tray reflect everything active),
 * while StickyManager decides which pinned∩actionable subset actually floats.
 */
export class StickyTaskStore {
  private tasks: StickyTaskDTO[] = [];

  setAll(tasks: StickyTaskDTO[]): void {
    this.tasks = tasks;
  }

  all(): StickyTaskDTO[] {
    return this.tasks;
  }

  find(id: string): StickyTaskDTO | undefined {
    return this.tasks.find((t) => t.taskId === id);
  }

  count(): number {
    return this.tasks.length;
  }

  /**
   * If `taskId` isn't in the store yet (a very fresh assign + immediate manual
   * pin before /tasks/sticky has been re-fetched), synthesise a minimal SENT
   * row so the caller's reconcile creates the window now rather than waiting
   * for the next list. The next setAll fills in the real fields (and status).
   */
  ensurePlaceholder(taskId: string): void {
    if (this.tasks.some((t) => t.taskId === taskId)) return;
    this.tasks = [
      ...this.tasks,
      {
        taskId,
        title: mainT("windows.loading"),
        description: "",
        senderUsername: "",
        myStatus: "SENT",
        actions: actionsFor("SENT"),
        statusVersion: 0,
      } as unknown as StickyTaskDTO,
    ];
  }
}
