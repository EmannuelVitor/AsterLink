"use strict";

/* ---------- chat ---------- */

// A conversa aberta: { friend, log, notice, input, send, gif, panel }.
let chatOpen = null;
const unreadSeen = new Map();

const gifsHidden = () => localStorage.getItem("asterlink.gifs") === "off";

const when = (ms) => {
  const date = new Date(ms);
  const time = date.toLocaleTimeString("pt-BR", { hour: "2-digit", minute: "2-digit" });
  return date.toDateString() === new Date().toDateString()
    ? time
    : `${date.toLocaleDateString("pt-BR", { day: "2-digit", month: "2-digit" })} ${time}`;
};

function gifImage(gif) {
  // O tamanho só se sabe quando carrega: quem estava no fim continua no fim.
  const image = () =>
    el("img", {
      class: "chat-gif",
      src: gif.url,
      alt: "GIF",
      onload: (e) => {
        const log = e.target.closest(".chat-log");
        if (log && log.scrollHeight - log.scrollTop - log.clientHeight < e.target.height + 60) log.scrollTop = log.scrollHeight;
      },
    });
  if (!gifsHidden()) return image();
  // Sem baixar nada do Klipy até a pessoa pedir.
  const show = button("Mostrar GIF", () => show.replaceWith(image()), "ghost", { "data-key": `gif:${gif.url}` });
  return show;
}

function bubble(message) {
  return el(
    "div",
    { class: `msg ${message.mine ? "mine" : ""}` },
    message.gif ? gifImage(message.gif) : null,
    message.text ? el("p", {}, message.text) : null,
    el("small", {}, when(message.at_ms)),
  );
}

async function loadChat() {
  const open = chatOpen;
  if (!open?.log.isConnected) return;
  const screen = await call("chat_open", { friend: open.friend.id });
  if (!screen || chatOpen !== open) return;
  const atEnd = open.log.scrollHeight - open.log.scrollTop - open.log.clientHeight < 40;
  const first = !open.log.childElementCount;
  const signature = JSON.stringify([screen.messages.at(-1)?.id, screen.messages.length, gifsHidden()]);
  if (signature !== open.signature) {
    open.signature = signature;
    swap(open.log, screen.messages.length ? screen.messages.map(bubble) : el("p", { class: "muted" }, "Nenhuma mensagem ainda."));
    if (atEnd || first) open.log.scrollTop = open.log.scrollHeight;
  }
  open.notice.textContent = screen.ready
    ? "Se a outra pessoa estiver offline, a mensagem espera por até 3 dias."
    : "Sem chat agora: sem conexão, ou o servidor de vocês precisa ser atualizado.";
  open.input.disabled = open.send.disabled = !screen.ready;
  open.gif.hidden = !screen.gifs;
  open.gif.disabled = !screen.ready;
  const friend = app.net.friends.find((f) => f.id === open.friend.id);
  if (friend) friend.unread = 0;
  unreadSeen.set(open.friend.id, 0);
  updateBadge();
}

async function sendChat(content) {
  const open = chatOpen;
  if (!open || open.sending) return false;
  open.sending = true;
  try {
    await invoke("chat_send", { friend: open.friend.id, content });
  } catch (error) {
    toast(error, true);
    return false;
  } finally {
    open.sending = false;
  }
  await loadChat();
  open.log.scrollTop = open.log.scrollHeight;
  return true;
}

function gifPanel() {
  const search = el("input", { class: "input", placeholder: "Search KLIPY", maxLength: 100, "data-key": "gif-query" });
  const grid = el("div", { class: "gif-grid" });
  const more = button("Mais", () => load(page + 1), "ghost", { "data-key": "gif-more" });
  let page = 1;
  let asked = 0;
  async function load(next = 1) {
    const mine = ++asked;
    page = next;
    if (next === 1) swap(grid, spinner());
    const found = await call("gif_search", { query: search.value, page: next });
    if (mine !== asked) return;
    if (!found) return swap(grid);
    const picks = found.items.map((item) => {
      const pick = el(
        "button",
        {
          type: "button",
          title: item.title,
          "aria-label": item.title || "GIF",
          "data-key": `pick:${item.url}`,
          onclick: async () => {
            const gif = { url: item.url, preview: item.preview, width: item.width, height: item.height };
            if (await sendChat({ text: "", gif })) chatOpen.panel.hidden = true;
          },
        },
        el("img", { src: item.preview, alt: "", loading: "lazy" }),
      );
      return pick;
    });
    if (next === 1) swap(grid, picks.length ? picks : el("p", { class: "muted" }, "Nada encontrado."));
    else grid.append(...picks);
    more.hidden = !found.has_next;
  }
  search.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      load();
    }
  });
  const panel = el(
    "div",
    { class: "gif-panel", hidden: true },
    el("div", { class: "row" }, search, button("Buscar", () => load(), "", { "data-key": "gif-search" })),
    grid,
    el("div", { class: "row" }, more, el("small", { class: "muted" }, "Powered by KLIPY")),
  );
  return { panel, search, load };
}

function openChat(friend) {
  const log = el("div", { class: "chat-log" });
  const notice = el("p", { class: "muted small" });
  const input = el("input", { class: "input grow", placeholder: "Mensagem", maxLength: 2000, "data-key": "chat-text" });
  const submit = async () => {
    const text = input.value.trim();
    if (!text) return;
    if (await sendChat({ text, gif: null })) input.value = "";
    input.focus();
  };
  input.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      submit();
    }
  });
  const send = button("Enviar", submit, "primary", { "data-key": "chat-send" });
  const gifs = gifPanel();
  const gif = button("GIF", () => {
    gifs.panel.hidden = !gifs.panel.hidden;
    log.classList.toggle("short", !gifs.panel.hidden);
    if (!gifs.panel.hidden) {
      gifs.load();
      gifs.search.focus();
    }
  }, "", { "data-key": "chat-gif", hidden: true });
  const show = el("input", {
    type: "checkbox",
    class: "switch",
    checked: !gifsHidden(),
    "data-key": "gifs-show",
    onchange: () => {
      localStorage.setItem("asterlink.gifs", show.checked ? "on" : "off");
      loadChat();
    },
  });
  const body = el(
    "div",
    { class: "chat" },
    log,
    gifs.panel,
    el("div", { class: "row" }, input, gif, send),
    notice,
    el("label", { class: "row small muted" }, show, "Mostrar GIFs"),
  );
  modal(friend.name, body, (close) => [
    button("Apagar conversa", () => confirmBox("Apagar conversa", `As mensagens com ${friend.name} saem deste PC.`, "Apagar", async () => {
      await call("chat_clear", { friend: friend.id });
      openChat(friend);
    }), "ghost"),
    button("Fechar", close, "ghost"),
  ]);
  chatOpen = { friend, log, notice, input, send, gif, panel: gifs.panel };
  loadChat().then(() => input.focus());
}

/** Chamado a cada mudança na rede: avisa do que chegou e atualiza a conversa. */
function chatNews() {
  for (const friend of app.net.friends) {
    const before = unreadSeen.get(friend.id) ?? 0;
    const showing = chatOpen?.log.isConnected && chatOpen.friend.id === friend.id;
    if (app.networkReady && friend.unread > before && !showing) toast(`Nova mensagem de ${friend.name}.`);
    unreadSeen.set(friend.id, friend.unread);
  }
  loadChat();
}
