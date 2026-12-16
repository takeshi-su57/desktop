// A small LuckyPlans server for the tests.
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import { WebSocketServer } from 'ws';

/**
 * Accepts ada@example.com with "right", and counts open live links. `think`
 * answers the desktop agent's steps: (text, JPEG) to a reply, or undefined for none.
 * `room` is the device room: what the app shares and reports, and commands for it.
 * `before` plays a server from before conversations per computer: it refuses
 * device ids the way graphql-js does. `agentDevices` lists the device id of
 * every agent call, null for one without.
 */
export async function standIn(think, { before = false } = {}) {
  const agent = { id: 'chat-1', status: 'ready', problem: null, messages: [] };
  const agentDevices = [];
  const room = {
    /** Every publish, oldest first. */
    shares: [],
    /** { id, ok, message } for every command the app answered. */
    reports: [],
    /** Handed out with the next publish. */
    waiting: [],
    /** Sends a command on the live link. */
    push: (command) => {
      for (const socket of sockets.clients)
        if (socket.allowed && socket.commands)
          socket.send(
            JSON.stringify({
              id: socket.commands,
              type: 'next',
              payload: { data: { desktopShareCommands: command } },
            }),
          );
    },
  };
  const server = createServer(async (request, response) => {
    if (request.method !== 'POST') return void response.writeHead(404).end();
    let body = '';
    for await (const part of request) body += part;
    const { query, variables } = JSON.parse(body);
    const answer = (value) => response.end(JSON.stringify(value));
    response.setHeader('content-type', 'application/json');
    if (!query.includes('signInWithPassword')) {
      if (request.headers.authorization !== 'Bearer secret-token')
        return void answer({ errors: [{ message: 'Unauthorized' }] });
      if (query.includes('publishDesktopShare')) {
        room.shares.push(variables.input);
        const commands = room.waiting.splice(0);
        return void answer({ data: { publishDesktopShare: { commands } } });
      }
      if (query.includes('reportDesktopShareCommand')) {
        room.reports.push(variables);
        return void answer({ data: { reportDesktopShareCommand: true } });
      }
      if (query.includes('RoleChat') || query.includes('roleChat')) {
        const device = variables.input?.deviceId ?? variables.deviceId ?? null;
        if (before && device !== null) {
          const message = variables.input
            ? 'Variable "$input" got invalid value; Field "deviceId" is not defined by type "AskRoleChatInput".'
            : 'Unknown argument "deviceId" on field "Query.roleChat".';
          return void answer({ errors: [{ message }] });
        }
        agentDevices.push(device);
      }
      if (query.includes('resetRoleChat')) {
        agent.messages = [];
        return void answer({ data: { resetRoleChat: true } });
      }
      if (query.includes('askRoleChat')) {
        const { text, screenshots } = variables.input;
        const turn = { id: `turn-${String(agent.messages.length + 1)}`, reply: null };
        agent.messages.push(turn);
        const jpeg = Buffer.from(screenshots[0].split(',')[1], 'base64');
        void Promise.resolve(think(text, jpeg)).then((reply) => (turn.reply = reply ?? null));
        return void answer({ data: { askRoleChat: agent } });
      }
      return void answer({ data: { roleChat: agent } });
    }
    const { email, password } = variables;
    const right = email === 'ada@example.com' && password === 'right';
    const signInWithPassword = {
      status: 'Active',
      accessToken: 'secret-token',
      displayName: 'Ada',
    };
    answer(
      right
        ? { data: { signInWithPassword } }
        : { data: null, errors: [{ message: 'Unauthorized' }] },
    );
  });
  const sockets = new WebSocketServer({
    server,
    path: '/graphql',
    handleProtocols: () => 'graphql-transport-ws',
  });
  sockets.on('connection', (socket) => {
    let timer;
    socket.on('close', () => clearInterval(timer));
    socket.on('message', (data) => {
      const message = JSON.parse(data);
      const send = (reply) => socket.send(JSON.stringify(reply));
      if (message.type === 'connection_init') {
        socket.allowed = message.payload.authorization === 'Bearer secret-token';
        send({ type: 'connection_ack' });
      } else if (message.type === 'subscribe' && message.payload.query.includes('desktopShare')) {
        // Commands are sent by room.push.
        if (socket.allowed && message.payload.variables.deviceId) socket.commands = message.id;
      } else if (message.type === 'subscribe') {
        const payload = socket.allowed
          ? { data: { extensionStatus: { version: '9.9.9', runState: 'Running' } } }
          : { errors: [{ message: 'Unauthorized' }] };
        const next = () => send({ id: message.id, type: 'next', payload });
        next();
        timer = setInterval(next, 500);
      }
    });
  });
  await new Promise((done) => server.listen(0, '127.0.0.1', done));
  return {
    url: `http://127.0.0.1:${server.address().port}`,
    room,
    agentDevices,
    links: () => [...sockets.clients].filter((socket) => socket.allowed).length,
    stop: () => {
      for (const socket of sockets.clients) socket.terminate();
      server.close();
      server.closeAllConnections();
    },
  };
}

/** Tries for 10 seconds. */
export async function eventually(what, check) {
  for (let i = 0; i < 100; i++) {
    if (await check()) return;
    await new Promise((done) => setTimeout(done, 100));
  }
  assert.fail(`never happened: ${what}`);
}
