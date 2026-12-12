// SurrealKV needs OPFS sync handles, available only in a dedicated worker.
import init, {
  boot, configure_inference, list_sessions, create_session, list_notes, save_note, start_turn,
} from "/wasm/medousa_browser.js";

const methods = { boot, configure_inference, list_sessions, create_session, list_notes, save_note, start_turn };
self.onmessage = async ({ data: { id, method, args } }) => {
  try {
    if (!Object.hasOwn(methods, method)) throw new Error("Unknown workshop operation");
    if (method === "boot") await init();
    if (method === "start_turn") args.push(event => self.postMessage({ id, event }));
    const result = await methods[method](...args);
    self.postMessage({ id, result });
  } catch (error) {
    self.postMessage({ id, error: String(error) });
  }
};
