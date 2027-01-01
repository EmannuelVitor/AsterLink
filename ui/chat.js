"use strict";

/* ---------- chat ---------- */

// O painel do canto. Recolhido, mostra a última mensagem de cada amigo;
// aberto, a lista e a conversa lado a lado.

// A conversa aberta: { id, log, list, head, notice, input, send, gif, panel, stick }.
let chatOpen = null;
const unreadSeen = new Map();
// Na tela do jogo o painel começa recolhido: a lista espremeria o menu.
let dockPeek = false;

const dock = () => document.getElementById("chatdock");
const gifsHidden = () => localStorage.getItem("asterlink.gifs") === "off";
const dockFolded = () => localStorage.getItem("asterlink.dock") !== "open";

const clockTime = (ms) => new Date(ms).toLocaleTimeString("pt-BR", { hour: "2-digit", minute: "2-digit" });
const shortDate = (ms) => new Date(ms).toLocaleDateString("pt-BR", { day: "2-digit", month: "2-digit" });
const sameDay = (a, b) => new Date(a).toDateString() === new Date(b).toDateString();
const dayName = (ms) =>
  sameDay(ms, Date.now()) ? "Hoje" : sameDay(ms, Date.now() - 864e5) ? "Ontem" : shortDate(ms);

/** Quem falou por último vem primeiro; sem conversa, quem está online. */
const threads = () =>
  [...app.net.friends].sort(
    (a, b) =>
      (b.last?.at_ms ?? 0) - (a.last?.at_ms ?? 0) ||
      Number(b.online) - Number(a.online) ||
      a.name.localeCompare(b.name, "pt-BR"),
  );

const face = (friend) =>
  el("span", { class: `face ${friend.online ? "online" : ""}` }, portrait(friend));

const previewText = (last) =>
  last.text ? `${last.mine ? "Você: " : ""}${last.text}` : last.mine ? "Você mandou um GIF" : "Mandou um GIF";
const lastWhen = (last) => (!last ? "" : sameDay(last.at_ms, Date.now()) ? clockTime(last.at_ms) : shortDate(last.at_ms));
const presence = (friend) => (friend.online ? "Online" : "Offline");

function threadRow(friend) {
  const last = friend.last;
  const preview = last ? previewText(last) : presence(friend);
  return el(
    "button",
    {
      type: "button",
      class: `thread ${friend.unread ? "unread" : ""}`,
      "data-key": `thread:${friend.id}`,
      "aria-current": chatOpen?.id === friend.id ? "true" : null,
      onclick: () => openChat(friend),
    },
    face(friend),
    el("strong", {}, friend.name),
    el("small", {}, lastWhen(last)),
    el("span", { class: "preview" }, preview),
    friend.unread ? el("b", { class: "count", "aria-label": `${friend.unread} não vistas` }, String(friend.unread)) : null,
  );
}

/* ----- o painel ----- */

/** Fechado, o painel é um pedaço da barra de baixo com quem falou por último. */
function peek(friend, unread, toggle) {
  const last = friend.last;
  return el(
    "button",
    {
      type: "button",
      class: `peek ${unread ? "unread" : ""}`,
      "data-key": "dock-last",
      onclick: () => (last ? openChat(friend) : toggle()),
    },
    face(friend),
    el("strong", {}, last ? friend.name : "Conversas"),
    el("small", {}, lastWhen(last)),
    el("span", { class: "preview" }, last ? previewText(last) : "Nenhuma mensagem ainda"),
    unread ? el("b", { class: "count", "aria-label": `${unread} não vistas` }, String(unread)) : null,
  );
}

/** Preso no canto. Recolhido é um pedaço da barra de baixo, nunca flutua: se
 *  for cobrir as dicas de teclas, encolhe. Aberto, senta em cima delas. */
function placeDock(box) {
  const bar = document.getElementById("hints");
  // Em janela estreita as últimas dicas somem: conta a última que aparece.
  const keys = [...bar.children].filter((n) => n.offsetWidth).at(-1);
  const inBar = box.classList.contains("folded") && bar.offsetHeight > 0;
  box.classList.remove("compact");
  box.classList.toggle("in-bar", inBar);
  const clash = bar.offsetHeight > 0 && keys && keys.getBoundingClientRect().right > box.getBoundingClientRect().left;
  if (inBar && clash) box.classList.add("compact");
  box.style.height = inBar ? `${bar.offsetHeight}px` : "";
  box.style.bottom = !inBar && clash ? `${bar.offsetHeight}px` : "0px";
}

function renderDock() {
  const box = dock();
  const visible = !app.info.network_error && app.net.friends.length > 0;
  if (chatOpen && !app.net.friends.some((f) => f.id === chatOpen.id)) chatOpen = null;
  box.hidden = !visible;
  document.body.classList.toggle("has-dock", visible);
  if (!visible) {
    main.style.paddingBottom = "";
    return;
  }
  box.classList.toggle("open", !!chatOpen);
  const inGame = app.view === "game";
  const folded = !chatOpen && (inGame ? !dockPeek : dockFolded());
  box.classList.toggle("folded", folded);
  placeDock(box);
  if (chatOpen) {
    const friend = app.net.friends.find((f) => f.id === chatOpen.id);
    swap(chatOpen.list, threads().map(threadRow));
    swap(
      chatOpen.head,
      face(friend),
      el("div", { class: "who" }, el("strong", {}, friend.name), el("small", { class: friend.online ? "here" : "" }, friend.online ? "Online" : "Offline")),
    );
    main.style.paddingBottom = "";
    return;
  }
  const unread = app.net.friends.reduce((sum, f) => sum + f.unread, 0);
  const toggle = () => {
    if (inGame) dockPeek = folded;
    else localStorage.setItem("asterlink.dock", folded ? "open" : "min");
    renderDock();
  };
  const label = folded ? "Mostrar conversas" : "Recolher conversas";
  const fold = el(
    "button",
    { type: "button", class: "solo dock-fold", "data-key": "dock-fold", "aria-expanded": String(!folded), "aria-label": label, title: label, onclick: toggle },
    el("span", { class: "chevron", "aria-hidden": "true" }),
  );
  const friends = threads();
  if (folded) swap(box, el("div", { class: "dock-row" }, peek(friends[0], unread, toggle), fold));
  else
    swap(
      box,
      el("div", { class: "dock-row dock-top" }, el("h2", {}, "Conversas"), unread ? el("b", { class: "count" }, String(unread)) : null, fold),
      el("div", { class: "threads" }, friends.map(threadRow)),
    );
  // Só o que o painel cobre da página vira espaço embaixo. Na tela do jogo,
  // a lista aberta passa por cima em vez de encolher o menu.
  const covered = inGame && !folded ? box.firstElementChild.offsetHeight : box.offsetHeight;
  const overlap = main.getBoundingClientRect().bottom - (box.getBoundingClientRect().bottom - covered);
  main.style.paddingBottom = overlap > 0 ? `${overlap + 8}px` : "";
}

function collapseChat() {
  const id = chatOpen?.id;
  if (!id) return;
  chatOpen = null;
  dock().replaceChildren();
  renderDock();
  dock().querySelector(`[data-key="thread:${CSS.escape(id)}"]`)?.focus({ preventScroll: true });
}

/* ----- a conversa ----- */

/** Fica no fim enquanto a pessoa não subir para ler o que passou. */
function toBottom(open) {
  if (open?.stick) open.log.scrollTop = open.log.scrollHeight;
}

function gifImage(gif) {
  const image = () => {
    // Reserva o espaço antes de carregar, para a conversa não pular.
    const scale = gif.width && gif.height ? Math.min(1, 220 / gif.width, 170 / gif.height) : 0;
    return el("img", {
      class: "chat-gif",
      src: gif.url,
      alt: "GIF",
      width: scale ? Math.round(gif.width * scale) : null,
      height: scale ? Math.round(gif.height * scale) : null,
      onload: () => toBottom(chatOpen),
    });
  };
  const kept = (img) =>
    el("div", { class: "chat-gif-box" }, img, gifHeart(gif, () => chatOpen?.refreshGifs()));
  if (!gifsHidden()) return kept(image());
  // Sem baixar nada do Klipy até a pessoa pedir.
  const show = button("Mostrar GIF", () => show.replaceWith(kept(image())), "ghost", { "data-key": `gif:${gif.url}` });
  return show;
}

/* ----- sugestão de mod ----- */

// Ícone e descrição de cada mod sugerido, para não pedir de novo.
const suggested = new Map();

function modInfo(game, fullName) {
  const key = `${game}/${fullName}`;
  if (!suggested.has(key)) {
    const query = { text: fullName, sort: "downloads", category: "", page: 0 };
    const found = invoke("search", { game, query })
      .then((page) => page.items.find((mod) => mod.full_name === fullName))
      .catch(() => (suggested.delete(key), null));
    suggested.set(key, found);
  }
  return suggested.get(key);
}

/** O nome e o autor saem do próprio `Autor-Nome`; o resto, da lista do jogo. */
function suggestionCard({ id, mine, suggestion: { game: gameId, full_name: fullName } }) {
  const game = app.games.find((g) => g.id === gameId);
  const cut = fullName.lastIndexOf("-");
  const icon = el("div", { class: "icon" });
  const about = el("p", { class: "sug-about" });
  const card = el(
    "div",
    { class: `msg sug ${mine ? "mine" : ""}` },
    el("small", { class: "sug-title" }, mine ? "Você sugeriu" : "Sugestão de mod"),
    el(
      "div",
      { class: "sug-head" },
      icon,
      el("div", { class: "grow" }, el("b", {}, fullName.slice(cut + 1)), el("small", {}, `${fullName.slice(0, cut)} · ${game?.name ?? "jogo desconhecido"}`)),
    ),
    about,
    game?.supported
      ? el(
          "div",
          { class: "sug-actions" },
          mine ? null : button("Instalar", () => installSuggestion(game, fullName), "primary", { "data-key": `sug-install:${id}` }),
          button("Ver mod", () => seeSuggestion(game, fullName), "", { "data-key": `sug-see:${id}` }),
        )
      : null,
  );
  // Só de jogo instalado: baixar a lista de um jogo que a pessoa não tem pesa à toa.
  if (game?.installed)
    modInfo(gameId, fullName).then((mod) => {
      if (!mod) return;
      icon.replaceWith(picture(mod.icon));
      about.textContent = mod.description;
      toBottom(chatOpen);
    });
  return card;
}

function seeSuggestion(game, fullName) {
  collapseChat();
  openGame(game);
  app.panel = "browse";
  app.query.text = fullName;
}

async function installSuggestion(game, fullName) {
  const [names, packs] = await Promise.all([call("profiles", { game: game.id }), call("modpacks")]);
  if (!names || !packs) return;
  // Modpack que segue alguém não aceita mudança.
  const followed = new Set(packs.filter((p) => p.game === game.id && !p.open).map((p) => p.profile));
  const mine = names.filter((name) => !followed.has(name));
  if (!mine.length) return toast("Você só tem modpacks que seguem amigos. Crie um seu em Modpacks.", true);
  const last = localStorage.getItem(`profile:${game.id}`);
  const select = el("select", { class: "input", "aria-label": "Modpack", "data-key": "sug-profile" }, mine.map((name) => el("option", { value: name, selected: name === last }, name)));
  modal(`Instalar ${fullName}`, el("label", { class: "field" }, el("span", { class: "muted small" }, `Em qual modpack de ${game.name}?`), select), (close) => [
    button("Cancelar", close, "ghost"),
    button("Instalar", () => {
      close();
      const profile = select.value;
      working(async () => {
        const result = await call("install_mod", { game: game.id, profile, fullName, version: null });
        if (!result) return;
        report(result, fullName);
        if (app.view === "game" && app.game.id === game.id && app.profile === profile) renderPanel();
      });
    }, "primary", { "data-key": "sug-confirm" }),
  ]);
}

/** Escolher para quem sugerir. O dono do modpack seguido vem primeiro. */
async function suggestMod(fullName) {
  const game = app.game.id;
  const info = await call("profile_info", { game, profile: app.profile });
  const owner = info?.follow?.owner_name;
  const friends = threads().sort((a, b) => Number(b.name === owner) - Number(a.name === owner));
  let close = () => {};
  const send = (friend) => async () => {
    close();
    const done = await call("chat_send", { friend: friend.id, content: { suggestion: { game, full_name: fullName } } });
    if (done === undefined) return;
    toast(`Sugestão enviada para ${friend.name}.`);
    if (chatOpen?.id === friend.id) loadChat();
  };
  const list = el("div", { class: "choices versions" }, friends.map((friend) =>
    button(
      friend.name === owner ? `${friend.name} · dono deste modpack` : friend.online ? friend.name : `${friend.name} · offline`,
      send(friend),
      "",
      { "data-key": `sug-to:${friend.id}` },
    )));
  close = modal(`Sugerir ${fullName}`, list, (c) => [button("Fechar", c, "ghost")]);
}

/** Os balões, com o dia entre eles e a hora uma vez por sequência. */
function bubbles(messages) {
  return messages.flatMap((message, i) => {
    const before = messages[i - 1];
    const after = messages[i + 1];
    const mine = message.mine ? "mine" : "";
    const runsOn = after && after.mine === message.mine && after.at_ms - message.at_ms < 5 * 60000 && sameDay(after.at_ms, message.at_ms);
    return [
      before && sameDay(before.at_ms, message.at_ms) ? null : el("div", { class: "day" }, dayName(message.at_ms)),
      message.suggestion
        ? suggestionCard(message)
        : el(
            "div",
            { class: `msg ${mine} ${message.gif && !message.text ? "only-gif" : ""}` },
            message.gif ? gifImage(message.gif) : null,
            message.text ? el("p", {}, message.text) : null,
          ),
      runsOn ? null : el("small", { class: `stamp ${mine}` }, clockTime(message.at_ms)),
    ];
  });
}

async function loadChat() {
  const open = chatOpen;
  if (!open) return;
  const screen = await call("chat_open", { friend: open.id });
  if (!screen || chatOpen !== open) return;
  const signature = JSON.stringify([screen.messages.at(-1)?.id, screen.messages.length, gifsHidden()]);
  if (signature !== open.signature) {
    open.signature = signature;
    swap(open.log, screen.messages.length ? bubbles(screen.messages) : el("p", { class: "empty" }, "Nenhuma mensagem ainda."));
    toBottom(open);
  }
  const friend = app.net.friends.find((f) => f.id === open.id);
  if (friend) {
    const unread=friend.unread;
    friend.unread = 0;
    friend.last = screen.messages.at(-1) ?? null;
    if(unread && app.view==="friends")friendsLive();
  }
  unreadSeen.set(open.id, 0);
  open.notice.textContent = !screen.ready
    ? "Sem chat agora: sem conexão, ou o servidor de vocês precisa ser atualizado."
    : friend && !friend.online
      ? "Offline: a mensagem espera por até 3 dias."
      : "";
  open.input.disabled = open.send.disabled = !screen.ready;
  open.gif.hidden = !screen.gifs;
  open.gif.disabled = !screen.ready;
  renderDock();
  updateBadge();
}

async function sendChat(content) {
  const open = chatOpen;
  if (!open || open.sending) return false;
  open.sending = true;
  try {
    await invoke("chat_send", { friend: open.id, content });
  } catch (error) {
    toast(error, true);
    return false;
  } finally {
    open.sending = false;
  }
  open.stick = true;
  await loadChat();
  return true;
}

// Atalhos para quem está no controle ou não quer digitar.
const GIF_SHORTCUTS = ["Oi", "Kkk", "Boa", "Bora", "Raiva", "Triste", "Amor", "Tchau"];
// Respostas já vistas nesta abertura do app: o Klipy limita os pedidos por hora.
const gifCache = new Map();

// Recentes, favoritos e categorias ficam só neste PC.
function storedList(key) {
  try {
    return JSON.parse(localStorage.getItem(key)) || [];
  } catch {
    return [];
  }
}

const keepList = (key, list) => localStorage.setItem(key, JSON.stringify(list));
const FAVORITE_GIFS = "asterlink.gifs.favorites";
const GIF_CATEGORIES = "asterlink.gifs.categories";
const recentGifs = () => storedList("asterlink.gifs.recent");
const favoriteGifs = () => storedList(FAVORITE_GIFS);
const gifCategories = () => storedList(GIF_CATEGORIES);
const isFavoriteGif = (url) => favoriteGifs().some((gif) => gif.url === url);
const heartName = (on) => (on ? "Tirar dos favoritos" : "Favoritar GIF");

function toggleFavoriteGif({ url, preview, width, height, title = "" }) {
  const list = favoriteGifs();
  const rest = list.filter((other) => other.url !== url);
  const added = { url, preview: preview || url, width, height, title, tags: [] };
  keepList(FAVORITE_GIFS, rest.length < list.length ? rest : [added, ...rest]);
}

/** O coração de um GIF, no painel e na conversa. */
function gifHeart(gif, after) {
  const on = isFavoriteGif(gif.url);
  return el(
    "button",
    {
      type: "button",
      class: "gif-heart",
      "data-fav": gif.url,
      "data-key": `fav:${gif.url}`,
      "aria-pressed": String(on),
      "aria-label": heartName(on),
      title: heartName(on),
      onclick: () => {
        toggleFavoriteGif(gif);
        // O mesmo GIF pode estar no painel e na conversa.
        for (const other of document.querySelectorAll("#chatdock [data-fav]")) {
          const marked = isFavoriteGif(other.dataset.fav);
          other.setAttribute("aria-pressed", String(marked));
          other.setAttribute("aria-label", heartName(marked));
          other.title = heartName(marked);
        }
        after();
      },
    },
    glyph("heart"),
  );
}

function rememberGif(item) {
  const rest = recentGifs().filter((other) => other.url !== item.url);
  localStorage.setItem("asterlink.gifs.recent", JSON.stringify([item, ...rest].slice(0, 18)));
}

function gifPanel() {
  const search = el("input", { class: "input", placeholder: "Search KLIPY", maxLength: 100, "data-key": "gif-query" });
  const chips = el("div", { class: "gif-chips" });
  const grid = el("div", { class: "gif-grid" });
  const status = el("p", { class: "gif-status" });
  const folders = el("div", { class: "gif-chips gif-folders", hidden: true });
  // O que está na tela: a busca ("" são os em alta), os recentes ou os favoritos.
  let query = "";
  let recents = false;
  let favorites = false;
  let folder = "";
  // O favorito que está sendo posto em categorias, e o campo de categoria nova.
  let tagging = "";
  let naming = false;
  let page = 1;
  let hasNext = false;
  let loading = false;
  let asked = 0;
  let heights = [];
  let timer = 0;

  function tile(item) {
    const gif = { url: item.url, preview: item.preview, width: item.width, height: item.height };
    const image = el("img", { src: item.preview, alt: "", loading: "lazy" });
    const heart = gifHeart({ ...gif, title: item.title }, () => (favorites ? showFavorites() : drawChips()));
    // Cada GIF no seu formato, sem cortar as pontas.
    if (item.width && item.height) image.style.aspectRatio = `${item.width} / ${item.height}`;
    const pickGif = el(
      "button",
      {
        type: "button",
        class: "gif-pick",
        title: item.title,
        "aria-label": item.title || "GIF",
        "data-key": `pick:${item.url}`,
        onclick: async () => {
          if (!(await sendChat({ text: "", gif }))) return;
          rememberGif({ ...gif, title: item.title });
          chatOpen.gif.click();
          chatOpen.input.focus();
        },
      },
      image,
    );
    const tag = favorites
      ? el(
          "button",
          {
            type: "button",
            class: "gif-tag",
            "data-key": `tag:${item.url}`,
            "aria-label": "Categorias deste GIF",
            title: "Categorias deste GIF",
            onclick: () => {
              tagging = item.url;
              naming = false;
              drawFolders();
              folders.querySelector("button")?.focus();
            },
          },
          glyph("folder"),
        )
      : null;
    return el("div", { class: "gif-tile" }, pickGif, heart, tag);
  }

  /** Cada um vai para a coluna mais baixa: o que já está na tela não se mexe. */
  function place(items) {
    for (const item of items) {
      const column = heights.indexOf(Math.min(...heights));
      grid.children[column].append(tile(item));
      heights[column] += item.width && item.height ? item.height / item.width : 1;
    }
  }

  function fill(items, empty = "Nada encontrado.") {
    heights = [0, 0, 0];
    if (!items.length) return swap(grid, el("p", { class: "empty" }, empty));
    swap(grid, heights.map(() => el("div", { class: "gif-col" })));
    place(items);
  }

  function drawChips() {
    const chip = (label, on, run) =>
      el("button", { type: "button", "aria-pressed": String(on), "data-key": `gif-chip:${label}`, onclick: run }, label);
    swap(
      chips,
      chip("Em alta", !recents && !favorites && !query, () => pick("")),
      chip("Favoritos", favorites, () => {
        tagging = "";
        naming = false;
        showFavorites();
      }),
      recentGifs().length ? chip("Recentes", recents, showRecents) : null,
      GIF_SHORTCUTS.map((word) => chip(word, !recents && !favorites && query === word, () => pick(word))),
    );
  }

  /** A segunda fileira dos favoritos: categorias, ou onde pôr um GIF. */
  function drawFolders() {
    folders.hidden = !favorites;
    if (!favorites) return swap(folders);
    const names = gifCategories();
    const option = (label, key, run, on) =>
      el("button", { type: "button", "data-key": key, "aria-pressed": on === undefined ? null : String(on), onclick: run }, label);
    const create = option("+ Categoria", "gif-folder-new", () => {
      naming = true;
      drawFolders();
      folders.querySelector("input").focus();
    });
    if (naming) {
      const field = el("input", {
        class: "input",
        placeholder: "Nome da categoria",
        "aria-label": "Nome da categoria",
        maxLength: 20,
        "data-key": "gif-folder-name",
      });
      const cancel = () => {
        naming = false;
        drawFolders();
      };
      field.addEventListener("keydown", (e) => {
        if (e.key !== "Enter" && e.key !== "Escape") return;
        e.preventDefault();
        e.stopPropagation();
        if (e.key === "Enter") createFolder(field.value);
        else cancel();
      });
      return swap(folders, field, option("Criar", "gif-folder-create", () => createFolder(field.value)), option("Cancelar", "gif-folder-cancel", cancel));
    }
    const gif = favoriteGifs().find((other) => other.url === tagging);
    if (gif) {
      return swap(
        folders,
        el("span", {}, "Pôr em:"),
        names.map((name) => option(name, `gif-tag-pick:${name}`, () => toggleTag(gif.url, name), gif.tags.includes(name))),
        create,
        option("Pronto", "gif-tag-done", () => {
          tagging = "";
          showFavorites();
        }),
      );
    }
    const open = (name) => () => {
      folder = name;
      showFavorites();
    };
    swap(
      folders,
      option("Todos", "gif-folder:Todos", open(""), !folder),
      names.map((name) => option(name, `gif-folder:${name}`, open(name), folder === name)),
      create,
      folder ? option("Apagar categoria", "gif-folder-delete", deleteFolder) : null,
    );
  }

  function toggleTag(url, name) {
    const list = favoriteGifs().map((gif) => {
      if (gif.url !== url) return gif;
      const tags = gif.tags.includes(name) ? gif.tags.filter((t) => t !== name) : [...gif.tags, name];
      return { ...gif, tags };
    });
    keepList(FAVORITE_GIFS, list);
    drawFolders();
  }

  function createFolder(value) {
    const name = value.trim();
    naming = false;
    if (!name) return drawFolders();
    const names = gifCategories();
    const known = names.find((other) => other.toLowerCase() === name.toLowerCase());
    if (!known) keepList(GIF_CATEGORIES, [...names, name]);
    const chosen = known ?? name;
    // Criada enquanto punha um GIF: ele já entra nela.
    if (tagging) {
      const gif = favoriteGifs().find((other) => other.url === tagging);
      if (gif && !gif.tags.includes(chosen)) return toggleTag(tagging, chosen);
      return drawFolders();
    }
    folder = chosen;
    showFavorites();
  }

  /** Apaga só a categoria: os GIFs continuam favoritos. */
  function deleteFolder() {
    keepList(GIF_CATEGORIES, gifCategories().filter((name) => name !== folder));
    keepList(FAVORITE_GIFS, favoriteGifs().map((gif) => ({ ...gif, tags: gif.tags.filter((name) => name !== folder) })));
    folder = "";
    showFavorites();
  }

  /** Para a busca que estiver a caminho: o que vem a seguir é deste PC. */
  function showLocal() {
    clearTimeout(timer);
    asked++;
    loading = hasNext = false;
    status.textContent = "";
    search.value = "";
  }

  function showFavorites() {
    showLocal();
    if (!favorites) grid.scrollTop = 0;
    recents = false;
    favorites = true;
    drawChips();
    drawFolders();
    fill(
      favoriteGifs().filter((gif) => !folder || gif.tags.includes(folder)),
      folder ? "Vazia. Em Todos, use a pasta de um GIF para pôr aqui." : "Toque no coração de um GIF para guardar aqui.",
    );
  }

  function pick(word) {
    search.value = word;
    load(word);
  }

  function showRecents() {
    showLocal();
    recents = true;
    favorites = false;
    grid.scrollTop = 0;
    drawChips();
    drawFolders();
    fill(recentGifs());
  }

  async function load(word = search.value.trim(), next = 1) {
    clearTimeout(timer);
    const mine = ++asked;
    query = word;
    recents = favorites = false;
    loading = true;
    drawChips();
    drawFolders();
    if (next === 1) {
      grid.scrollTop = 0;
      swap(grid, spinner());
    }
    status.textContent = next > 1 ? "Carregando mais..." : "";
    const key = `${word.toLowerCase()}|${next}`;
    const found = gifCache.get(key) ?? (await call("gif_search", { query: word, page: next }));
    if (mine !== asked) return;
    loading = false;
    status.textContent = "";
    if (!found) {
      // Parar aqui: insistir só gastaria o limite de pedidos.
      hasNext = false;
      if (next === 1) swap(grid);
      return;
    }
    gifCache.set(key, found);
    page = next;
    hasNext = found.has_next;
    if (next === 1) fill(found.items);
    else place(found.items);
  }

  grid.addEventListener("scroll", () => {
    if (hasNext && !loading && grid.scrollHeight - grid.scrollTop - grid.clientHeight < 240) load(query, page + 1);
  });
  // Busca enquanto digita, esperando a pessoa parar.
  search.addEventListener("input", () => {
    clearTimeout(timer);
    const word = search.value.trim();
    if (word.length === 1 || word === query) return;
    timer = setTimeout(() => load(word), 600);
  });
  search.addEventListener("keydown", (e) => {
    if (e.key === "Enter") {
      e.preventDefault();
      load();
    }
  });

  const panel = el(
    "div",
    { class: "gif-panel", hidden: true },
    search,
    chips,
    folders,
    grid,
    status,
    el("small", { class: "gif-credit" }, "Powered by KLIPY"),
  );
  const reopen = () => (favorites ? showFavorites() : recents ? showRecents() : load(query));
  // Um coração tocado na conversa muda o que os favoritos mostram.
  const refresh = () => (favorites ? showFavorites() : drawChips());
  return { panel, search, load: reopen, refresh };
}

function chatOptions() {
  const friend = app.net.friends.find((f) => f.id === chatOpen?.id);
  if (!friend) return;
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
  modal(friend.name, el("label", { class: "chat-option" }, "Mostrar GIFs", show), (close) => [
    button("Apagar conversa", () => confirmBox("Apagar conversa", `As mensagens com ${friend.name} saem deste PC.`, "Apagar", async () => {
      await call("chat_clear", { friend: friend.id });
      friend.last = null;
      openChat(friend);
    }), "ghost"),
    button("Fechar", close, "ghost"),
  ]);
}

function openChat(friend) {
  closeModal?.();
  const log = el("div", { class: "chat-log" });
  const list = el("div", { class: "threads" });
  const head = el("div", { class: "head-who" });
  const notice = el("p", { class: "notice-line" });
  const input = el("input", { class: "input", placeholder: `Mensagem para ${friend.name}`, maxLength: 2000, "data-key": "chat-text" });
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
  const send = el("button", { type: "button", class: "send", "data-key": "chat-send", "aria-label": "Enviar", title: "Enviar", onclick: submit }, glyph("send"));
  const gifs = gifPanel();
  const gif = button("GIF", () => {
    gifs.panel.hidden = !gifs.panel.hidden;
    gif.setAttribute("aria-expanded", String(!gifs.panel.hidden));
    if (!gifs.panel.hidden) {
      gifs.load();
      gifs.search.focus();
    }
  }, "gif-toggle", { "data-key": "chat-gif", hidden: true });

  chatOpen = { id: friend.id, log, list, head, notice, input, send, gif, panel: gifs.panel, refreshGifs: gifs.refresh, stick: true };
  const open = chatOpen;
  log.addEventListener("scroll", () => (open.stick = log.scrollHeight - log.scrollTop - log.clientHeight < 40));
  // Abrir o GIF ou mudar a janela encolhe a conversa: o fim continua à vista.
  new ResizeObserver(() => toBottom(open)).observe(log);

  dock().replaceChildren(
    el("div", { class: "dock-list" }, el("h2", {}, "Conversas"), list),
    el(
      "div",
      { class: "dock-talk" },
      el(
        "div",
        { class: "dock-head" },
        head,
        iconAction("more", "Opções da conversa", chatOptions, "chat-options"),
        el("button", { type: "button", class: "solo fold", "data-key": "chat-fold", "aria-label": "Recolher", title: "Recolher (Esc)", onclick: collapseChat }, el("span", { class: "chevron" })),
      ),
      log,
      gifs.panel,
      notice,
      el("div", { class: "composer" }, el("div", { class: "write" }, input, gif), send),
    ),
  );
  renderDock();
  loadChat().then(() => chatOpen === open && input.focus());
}

window.addEventListener("resize", () => app.info && renderDock());

/** Chamado a cada mudança na rede: avisa do que chegou e atualiza o painel. */
function chatNews() {
  for (const friend of app.net.friends) {
    const before = unreadSeen.get(friend.id) ?? 0;
    const showing = chatOpen?.id === friend.id && !away();
    if (app.networkReady && friend.unread > before) {
      windowsNotice(friend.name, friend.last?.text || "GIF");
      if (!showing){station.play('message');toast(`Nova mensagem de ${friend.name}.`)}
    }
    unreadSeen.set(friend.id, friend.unread);
  }
  renderDock();
  // Abrir a conversa marca como visto: com a janela guardada, ninguém viu.
  if (!away()) loadChat();
}
