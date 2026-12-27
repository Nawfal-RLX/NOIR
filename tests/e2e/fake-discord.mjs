// A Discord of our own for the tests: it listens on `discord-ipc-0` in a folder the test chooses, greets and answers
// the way Discord's documented local protocol says, and writes down every byte it is given. It shows how NOIR
// behaves towards that protocol; it does not show what the real Discord app does with it (that has never been run
// here). Used by the end-to-end tests (tests/e2e/discord.test.mjs) and by scripts/dev/discord-window.mjs.
import path from 'node:path';
import net from 'node:net';
import { rm } from 'node:fs/promises';

export const APPLICATION_ID = '1574315785575202906';

/** Discord, as far as the protocol goes: `u32 opcode | u32 length | JSON`, little endian. */
export class FakeDiscord {
  constructor(dir) {
    this.path = path.join(dir, 'discord-ipc-0');
    this.server = null;
    this.sockets = new Set();
    this.connections = 0;
    this.handshakes = [];
    this.commands = [];
    this.raw = '';
  }

  async start() {
    await rm(this.path, { force: true });
    this.server = net.createServer((socket) => this.accept(socket));
    await new Promise((resolve, reject) => {
      this.server.once('error', reject);
      this.server.listen(this.path, resolve);
    });
  }

  /** Discord quits: nothing listens and every connection is gone. */
  async quit() {
    for (const socket of this.sockets) socket.destroy();
    this.sockets.clear();
    await new Promise((resolve) => (this.server ? this.server.close(resolve) : resolve()));
    this.server = null;
    await rm(this.path, { force: true });
  }

  /** Forgets what was seen (the connections that are open stay open). */
  forget() {
    this.connections = 0;
    this.handshakes = [];
    this.commands = [];
    this.raw = '';
  }

  accept(socket) {
    this.connections += 1;
    this.sockets.add(socket);
    let buffer = Buffer.alloc(0);
    socket.on('data', (chunk) => {
      buffer = Buffer.concat([buffer, chunk]);
      while (buffer.length >= 8) {
        const op = buffer.readUInt32LE(0);
        const length = buffer.readUInt32LE(4);
        if (buffer.length < 8 + length) break;
        const payload = buffer.subarray(8, 8 + length).toString('utf8');
        buffer = buffer.subarray(8 + length);
        this.raw += payload;
        this.frame(socket, op, payload);
      }
    });
    socket.on('close', () => this.sockets.delete(socket));
    socket.on('error', () => {});
  }

  frame(socket, op, payload) {
    const send = (code, value) => {
      const body = Buffer.from(JSON.stringify(value));
      const head = Buffer.alloc(8);
      head.writeUInt32LE(code, 0);
      head.writeUInt32LE(body.length, 4);
      socket.write(Buffer.concat([head, body]));
    };
    if (op === 0) {
      this.handshakes.push(JSON.parse(payload));
      send(1, { cmd: 'DISPATCH', evt: 'READY', nonce: null, data: { v: 1, config: {}, user: { id: '1', username: 'e2e-user', global_name: 'E2E User' } } });
    } else if (op === 1) {
      const command = JSON.parse(payload);
      this.commands.push(command);
      send(1, { cmd: command.cmd, evt: null, data: {}, nonce: command.nonce });
    }
  }

  get connected() {
    return this.sockets.size;
  }

  /** The profile as last set: the `activity` object, or null where the line was cleared. */
  get last() {
    const set = this.commands.filter((c) => c.cmd === 'SET_ACTIVITY');
    const command = set.at(-1);
    return command ? (command.args.activity ?? null) : undefined;
  }
}
