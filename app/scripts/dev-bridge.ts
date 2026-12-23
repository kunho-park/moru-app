import type { ServerWebSocket } from 'bun';
import { missing, nativeCommands } from './nativeCommands';

const site = 'http://127.0.0.1:5190';
const endpoint = '/_moru/ipc';
const maxFrame = 16 * 1024 * 1024;
const maxSockets = 16;
const [binary, fixture, ...options] = Bun.argv.slice(2);
if (!binary || !fixture) {
  throw new Error('Usage: bun app/scripts/dev-bridge.ts <host-binary> <fixture-folder> [--model-origin http://127.0.0.1:PORT] [--web-origin http://127.0.0.1:PORT] [--interactive]');
}

// The host reads its own envelope; what the installed app would turn down is turned down here.
const commands = nativeCommands(await Bun.file(new URL('../src-tauri/src/main.rs', import.meta.url)).text());
const host = Bun.spawn([binary, fixture, ...options], { stdin: 'pipe', stdout: 'pipe', stderr: 'inherit' });
type SocketData = { requestId: number | null };
const waiters = new Map<number, ServerWebSocket<SocketData>>();
let sequence = 0;
let sockets = 0;

function fail(socket: ServerWebSocket<SocketData>, message: string) {
  socket.send(JSON.stringify({ error: message }));
  socket.close(1000);
}

function listen() {
  return Bun.serve<SocketData>({
    hostname: '127.0.0.1',
    port: 5191,
    fetch(request, server) {
      const url = new URL(request.url);
      if (url.pathname !== endpoint || url.search || request.method !== 'GET') {
        return new Response('Not found', { status: 404 });
      }
      if (request.headers.get('Host') !== '127.0.0.1:5190' || request.headers.get('Origin') !== site) {
        return new Response('Forbidden', { status: 403 });
      }
      if (sockets >= maxSockets) return new Response('Too many QA requests', { status: 503 });
      if (!server.upgrade(request, { data: { requestId: null } })) {
        return new Response('WebSocket required', { status: 426 });
      }
      return undefined;
    },
    websocket: {
      idleTimeout: 0,
      maxPayloadLength: maxFrame,
      backpressureLimit: maxFrame * 2,
      open() { sockets += 1; },
      async message(socket, data) {
        if (socket.data.requestId !== null) {
          fail(socket, 'Only one native command is accepted per QA connection.');
          return;
        }
        if (typeof data !== 'string') {
          fail(socket, 'Expected a JSON command.');
          return;
        }
        let command: string;
        let args: object;
        let listens: boolean;
        try {
          const request = JSON.parse(data);
          if (!request || typeof request.command !== 'string' || !request.args ||
              typeof request.args !== 'object' || Array.isArray(request.args)) {
            throw new Error('Invalid envelope');
          }
          ({ command, args, listens } = request);
        } catch {
          fail(socket, 'Invalid QA command envelope.');
          return;
        }
        const needs = commands.get(command);
        const without = needs && missing(command, needs, args, listens);
        if (without) {
          fail(socket, without);
          return;
        }
        const id = ++sequence;
        socket.data.requestId = id;
        waiters.set(id, socket);
        try {
          host.stdin.write(`${JSON.stringify({ request_id: id, command, args })}\n`);
          await host.stdin.flush();
        } catch {
          waiters.delete(id);
          fail(socket, 'The native QA host could not accept the command.');
        }
      },
      close(socket) {
        sockets -= 1;
        if (socket.data.requestId !== null) waiters.delete(socket.data.requestId);
      },
    },
  });
}

const server = (() => {
  try { return listen(); }
  catch (error) { host.kill(); throw error; }
})();
console.error(`QA relay ready: ${site}${endpoint} via http://${server.hostname}:${server.port}`);

try {
  let remainder = '';
  for await (const chunk of host.stdout.pipeThrough(new TextDecoderStream())) {
    const text = remainder + chunk;
    let start = 0;
    for (let end = text.indexOf('\n'); end !== -1; end = text.indexOf('\n', start)) {
      const { request_id, ...message } = JSON.parse(text.slice(start, end));
      start = end + 1;
      const socket = waiters.get(request_id);
      if (!socket) continue;
      socket.send(JSON.stringify(message));
      if ('result' in message || 'error' in message) {
        waiters.delete(request_id);
        socket.close(1000);
      }
    }
    remainder = text.slice(start);
  }
} finally {
  for (const socket of waiters.values()) fail(socket, 'The native QA host disconnected.');
  server.stop(true);
  host.stdin.end();
}
process.exitCode = await host.exited;
