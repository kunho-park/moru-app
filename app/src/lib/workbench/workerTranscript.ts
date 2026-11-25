import type { JobEvent } from './ipc';

type Assignment = Extract<JobEvent, { event: 'batch_started' }>;
type Reply = Extract<JobEvent, { event: 'batch_finished' }>;
type Stop = 'paused' | 'cancelled' | 'interrupted';
export type WorkerState = Reply['status'] | 'active' | Stop;
export type WorkerRequest = {
  task: Assignment;
  started: number;
  ended: number | null;
  finishOrder: number;
  status: WorkerState;
  reply: Reply | null;
};

// The native channel limits both the number and length of samples. Preserve that
// small preview, not legacy entry events, serialized prompts or model streams.
// Request IDs are local to a single invocation, so a resumed run gets a new book.
export const recentRequestLimit = 24;
export function createWorkerTranscript() {
  return {
    rows: [] as WorkerRequest[],
    selected: null as number | null,
    active: 0,
    finished: 0,
    omitted: 0,

    accept(message: Assignment | Reply, time: number): void {
      const worker = this.rows.find(row => row.task.request_id === message.request_id);
      if (message.event === 'batch_started') {
        if (worker) return;
        this.rows.push({ task: message, started: time, ended: null, finishOrder: 0, status: 'active', reply: null });
        this.active++;
      } else if (worker?.status === 'active') {
        worker.reply = message;
        worker.status = message.status;
        worker.ended = time;
        this.active--;
        worker.finishOrder = ++this.finished;
        this.trim();
      }
    },

    end(status: Stop, time: number): void {
      for (const worker of this.rows) {
        if (worker.status !== 'active') continue;
        worker.status = status;
        worker.ended = time;
        worker.finishOrder = ++this.finished;
      }
      this.active = 0;
      this.trim();
    },

    select(id: number): void {
      this.selected = this.selected === id ? null : id;
      this.trim();
    },

    trim(): void {
      // Keep all in-flight calls, the newest settled requests, and one older
      // request if someone is reading it. Never close a disclosure on a reply.
      const cutoff = this.finished - recentRequestLimit;
      if (cutoff <= 0) return;
      for (let i = this.rows.length - 1; i >= 0; i--) {
        const worker = this.rows[i]!;
        if (!worker.finishOrder || worker.finishOrder > cutoff || worker.task.request_id === this.selected) continue;
        this.rows.splice(i, 1);
        this.omitted++;
      }
    },
  };
}
