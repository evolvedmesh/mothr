// The web app's service worker: it shows what the hub pushes (crates/mothr-remote/src/push.rs)
// while the app isn't on screen, sends the answers given from a notification, and opens the chat.

// A new version takes over at once: it keeps nothing.
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (e) => e.waitUntil(self.clients.claim()));

const pages = () => self.clients.matchAll({ type: "window", includeUncontrolled: true });

// Safari ends a subscription whose pushes show nothing.
const mustShow = /^((?!chrome|chromium|android|crios|fxios).)*safari/i.test(self.navigator.userAgent);

self.addEventListener("push", (e) => {
  let n;
  try {
    n = e.data.json();
  } catch {
    n = { key: "unknown", title: "Mothr" };
  }
  e.waitUntil(show(n));
});

async function show(n) {
  // Requests answered since, here or on another device.
  if (n.open) {
    for (const old of await self.registration.getNotifications()) {
      if (old.data?.waiting && old.tag !== n.key && !n.open.includes(old.tag)) old.close();
    }
  }
  // The app is in front of the user and shows it itself.
  if (!mustShow && n.key !== "test" && (await pages()).some((c) => c.focused && c.visibilityState === "visible")) return;
  const replies = (n.replies ?? []).slice(0, self.Notification?.maxActions ?? 2);
  await self.registration.showNotification(n.title, {
    body: [n.body, n.context].filter(Boolean).join("\n"),
    tag: n.key,
    icon: "/icon.png",
    timestamp: n.at,
    // A question stays until it is answered or put away.
    requireInteraction: Boolean(n.waiting),
    actions: [...replies.map((r, i) => ({ action: String(i), title: r.label })), ...(n.link ? [{ action: "link", title: n.link }] : [])],
    data: { key: n.key, chat: n.chat, url: n.url, waiting: n.waiting, commands: replies.map((r) => r.command) },
  });
}

self.addEventListener("notificationclick", (e) => {
  e.notification.close();
  const { key, chat, url, commands } = e.notification.data ?? {};
  // Read here is read everywhere.
  const alert = key?.startsWith("alert/") && key.slice("alert/".length);
  if (alert) e.waitUntil(send({ type: "see_alerts", ids: [alert] }).catch(() => {}));
  if (e.action === "link" && url) return e.waitUntil(self.clients.openWindow(url));
  const command = e.action ? commands?.[Number(e.action)] : undefined;
  e.waitUntil(command && chat ? answer(chat, command) : open(chat, url));
});

const send = (command) =>
  fetch("/api/command", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify(command) });

async function answer(chat, command) {
  let why = "Your computer can't be reached";
  try {
    const r = await send({ type: "session", id: chat, command });
    if (r.ok) return;
    why = (await r.json()).error ?? why;
  } catch {
    // Said below.
  }
  await self.registration.showNotification("Your answer wasn't sent", { body: why, icon: "/icon.png", tag: `failed/${chat}`, data: { chat } });
}

async function open(chat, url) {
  if (!chat && url) return self.clients.openWindow(url);
  const page = (await pages())[0];
  if (!page) return self.clients.openWindow(chat ? `/?chat=${encodeURIComponent(chat)}` : "/");
  if (chat) page.postMessage({ open: chat });
  return page.focus();
}
