import type { StickyTaskDTO } from "@taskboard/app";

export interface StickyTasksPayload {
  tasks: StickyTaskDTO[];
  index: number;
}

declare global {
  interface Window {
    sticky: {
      collapsed: boolean;
      manualResize: boolean;
      dragStart: (drag: string) => void;
      dragEnd: () => void;
      onTasks: (cb: (payload: StickyTasksPayload) => void) => () => void;
      act: (taskId: string, action: string) => void;
      next: () => void;
      prev: () => void;
      setCollapsed: (collapsed: boolean) => void;
      setBackgroundColor: (color: string) => void;
      nativeTransparency: boolean;
      ready: () => void;
      unpin: (taskId: string) => void;
      openChat: (taskId: string) => void;
      comments: {
        list: (taskId: string, cursor: string | null, limit: number) => Promise<unknown>;
        post: (taskId: string, body: string) => Promise<unknown>;
        replies: (taskId: string, commentId: string, cursor: string | null, limit: number) => Promise<unknown>;
        postReply: (taskId: string, commentId: string, body: string) => Promise<unknown>;
      };
    };
  }
}
