// The connection to the server: protocol commands out, state pushes in.
//
// Commands are the same JSON objects every other client sends. Each request
// carries a "tag" that the server echoes, so replies can be matched up with
// the promises waiting for them. The server also pushes the whole state
// whenever anything changes, whoever caused it.

/**
 * @param {{
 *   onState: (state: any) => void,
 *   onTime: (tick: {time_ps: number, time: string}) => void,
 *   onStatus: (connected: boolean) => void,
 * }} handlers
 */
export function connect({ onState, onTime, onStatus }) {
  /** @type {WebSocket} */
  let socket;
  let nextTag = 1;
  /** @type {Map<number, {resolve: (value: any) => void, reject: (error: Error) => void}>} */
  const waiting = new Map();

  function open() {
    const scheme = location.protocol === "https:" ? "wss" : "ws";
    socket = new WebSocket(`${scheme}://${location.host}/api/ws`);
    socket.onopen = () => onStatus(true);
    socket.onmessage = (event) => {
      const message = JSON.parse(event.data);
      if (message.event === "state") {
        onState(message.state);
      } else if (message.event === "time") {
        onTime(message);
      } else if (message.tag !== undefined) {
        const entry = waiting.get(message.tag);
        waiting.delete(message.tag);
        if (!entry) return;
        if (message.ok) {
          entry.resolve(message.result);
        } else {
          entry.reject(Object.assign(new Error(message.error.message), { code: message.error.code }));
        }
      }
    };
    socket.onclose = () => {
      onStatus(false);
      for (const entry of waiting.values()) entry.reject(new Error("disconnected from the server"));
      waiting.clear();
      setTimeout(open, 1000);
    };
  }
  open();

  return {
    /**
     * Send one command; resolves with its result or rejects with an Error
     * carrying the protocol error `code`.
     * @param {string} cmd
     * @param {Record<string, any>} [args]
     * @returns {Promise<any>}
     */
    send(cmd, args = {}) {
      return new Promise((resolve, reject) => {
        if (socket.readyState !== WebSocket.OPEN) {
          reject(new Error("not connected to the server"));
          return;
        }
        const tag = nextTag++;
        waiting.set(tag, { resolve, reject });
        socket.send(JSON.stringify({ tag, cmd, ...args }));
      });
    },
  };
}
