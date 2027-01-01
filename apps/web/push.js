// Notifications while the page isn't in front: the browser's side of Web Push. The hub's is
// crates/mothr-remote/src/push.rs; what shows them is its assets/sw.js.

let state = "off";
let registration;
let changed = () => {};

function unavailable() {
  if (!window.isSecureContext) return "insecure";
  if ("serviceWorker" in navigator && "PushManager" in window && "Notification" in window) return undefined;
  // Safari on iPhones and iPads has them for installed web apps only.
  return navigator.standalone === false ? "install" : "unsupported";
}

async function api(method, path, body) {
  const r = await fetch(path, { method, headers: body && { "content-type": "application/json" }, body: body && JSON.stringify(body) });
  const answer = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(answer.error ?? `Your computer answered ${r.status}`);
  return answer;
}

const subscription = async () => (await registration?.pushManager.getSubscription()) ?? undefined;

async function look() {
  const before = state;
  const why = unavailable();
  if (why) state = why;
  else if (Notification.permission === "denied") state = "blocked";
  else state = Notification.permission === "granted" && (await subscription()) ? "on" : "off";
  if (state !== before) changed();
}

function sameKey(a, b) {
  if (!a) return true;
  const x = new Uint8Array(a);
  return x.length === b.length && x.every((v, i) => v === b[i]);
}

const bytes = (b64) => Uint8Array.from(atob(b64.replace(/-/g, "+").replace(/_/g, "/")), (c) => c.charCodeAt(0));

async function subscribe(prefs) {
  const key = bytes((await api("GET", "/api/push")).key);
  let s = await subscription();
  // Made for another hub that had this address before.
  if (s && !sameKey(s.options.applicationServerKey, key)) {
    await s.unsubscribe();
    s = undefined;
  }
  s ??= await registration.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key });
  await api("POST", "/api/push", { subscription: s.toJSON(), prefs: JSON.parse(prefs) });
}

/** `open` gets the chat of a tapped notification; `change` is told when `push_state` is another. */
export function push_start(prefs, open, change) {
  changed = change;
  const why = unavailable();
  if (why) {
    state = why;
    return;
  }
  navigator.serviceWorker.addEventListener("message", (e) => {
    if (typeof e.data?.open === "string") open(e.data.open);
  });
  (async () => {
    registration = await navigator.serviceWorker.register("/sw.js");
    await look();
    // The hub may have forgotten this browser, or never heard of the last change.
    if (state === "on") await subscribe(prefs);
  })().catch((e) => console.warn("notifications:", e));
}

export function push_state() {
  return state;
}

export async function push_on(prefs) {
  // Asked first, while the browser still sees it as the answer to a click.
  await Notification.requestPermission();
  registration ??= await navigator.serviceWorker.register("/sw.js");
  await navigator.serviceWorker.ready;
  if (Notification.permission === "granted") {
    try {
      await subscribe(prefs);
    } catch (e) {
      // A subscription the hub doesn't know of would look as if it worked.
      await (await subscription())?.unsubscribe();
      throw e;
    } finally {
      await look();
    }
  }
  await look();
}

export async function push_off() {
  const s = await subscription();
  if (s) {
    await s.unsubscribe();
    await api("DELETE", "/api/push", { endpoint: s.endpoint });
  }
  await look();
}

/** The user chose other things to be told about. */
export async function push_prefs(prefs) {
  if (state === "on") await subscribe(prefs);
}

export async function push_test() {
  const s = await subscription();
  if (s) await api("POST", "/api/push/test", { endpoint: s.endpoint });
}
