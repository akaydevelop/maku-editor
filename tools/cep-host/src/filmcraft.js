// FilmCraft's control channel: JSON lines over TCP, each request carrying the session token.
'use strict';

const net = require('net');

class FilmCraftClient {
  constructor(port, token) {
    this.port = port;
    this.token = token;
    this.seq = 0;
    this.pending = new Map();
    this.socket = null;
    this.buffer = '';
  }

  connect() {
    return new Promise((resolve, reject) => {
      const s = net.createConnection({ host: '127.0.0.1', port: this.port });
      s.setEncoding('utf8');
      s.once('connect', () => {
        this.socket = s;
        resolve();
      });
      s.once('error', reject);
      s.on('data', (chunk) => {
        this.buffer += chunk;
        let nl;
        while ((nl = this.buffer.indexOf('\n')) >= 0) {
          const line = this.buffer.slice(0, nl).trim();
          this.buffer = this.buffer.slice(nl + 1);
          if (!line) continue;
          let msg;
          try {
            msg = JSON.parse(line);
          } catch {
            continue;
          }
          const p = this.pending.get(msg.id);
          if (!p) continue;
          this.pending.delete(msg.id);
          if (msg.ok === false || msg.error) p.reject(new Error(typeof msg.error === 'string' ? msg.error : JSON.stringify(msg.error)));
          else p.resolve(msg.result);
        }
      });
      s.on('close', () => {
        for (const p of this.pending.values()) p.reject(new Error('FilmCraft closed the control channel'));
        this.pending.clear();
        this.socket = null;
      });
    });
  }

  /** `method` is a control method (`engine.execute`, `ui.inspect`…), or an engine command id. */
  async request(method, params = {}) {
    for (let attempt = 0; ; attempt++) {
      try {
        return await this.send(method, params);
      } catch (e) {
        // The control port opens before the first frame; FilmCraft asks to send again until then.
        if (attempt > 240 || !/still starting/.test(e.message)) throw e;
        await new Promise((r) => setTimeout(r, 250));
      }
    }
  }

  async send(method, params) {
    if (!this.socket) await this.connect();
    const control = /^(engine|ui|app|perf)\./.test(method) && !/^(app\.quit)$/.test(method);
    const body = control ? { method, params } : { method: 'engine.execute', params: { command: method, params } };
    const id = ++this.seq;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.socket.write(JSON.stringify({ id, token: this.token, ...body }) + '\n');
    });
  }
}

module.exports = { FilmCraftClient };
