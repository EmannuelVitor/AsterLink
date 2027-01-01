"use strict";

const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const main = document.getElementById("main");
const modalRoot = document.getElementById("modal-root");
const app = {
  view: "games",
  info: null,
  games: [],
  gameFilter: "",
  game: null,
  profile: null,
  panel: "installed",
  query: { text: "", sort: "downloads", category: "", page: 0 },
  /** Busca dentro de "Meus mods". */
  modFilter: "",
  modStatus: "all",
  packFilter: "",
  /** Arquivo de configuração aberto. */
  configFile: null,
  net: { status: { state: "unset" }, friends: [], requests: [], outgoing: [] },
  myCode: null,
  party: { party: null, invites: [] },
  card: { color: 0, phrase: "", game: "", photo: "" },
  busy: false,
  art: new Map(),
};

/* ---------- utilidades ---------- */

// Todo texto vindo de fora entra como nó de texto, nunca como HTML.
function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value === undefined || value === null || value === false) continue;
    if (key === "class") node.className = value;
    else if (key.startsWith("on")) node.addEventListener(key.slice(2), value);
    else if (key in node) node[key] = value;
    else node.setAttribute(key, value);
  }
  for (const child of children.flat()) {
    if (child === undefined || child === null || child === false) continue;
    node.append(child);
  }
  return node;
}

const button = (label, onclick, kind = "", props = {}) =>
  el("button", { class: `btn ${kind}`, type: "button", onclick, "data-key": label, ...props }, label);

const spinner = () => el("div", { class: "spinner", "aria-label": "Carregando" });

const number = (n) => new Intl.NumberFormat("pt-BR", { notation: "compact" }).format(n);

function toast(message, error = false) {
  const node = el("div", { class: `toast ${error ? "error" : ""}` }, String(message));
  document.getElementById("toasts").append(node);
  setTimeout(() => node.remove(), error ? 9000 : 4500);
}

/** Chama o Rust e mostra o erro, se houver. Devolve undefined quando falha. */
async function call(command, args) {
  try {
    return await invoke(command, args);
  } catch (error) {
    toast(error, true);
    return undefined;
  }
}

/** Para operações demoradas: impede cliques duplos e esconde a barra no fim. */
async function working(task) {
  if (app.busy) {
    toast("Espere a tarefa atual terminar.");
    return;
  }
  app.busy = true;
  document.body.style.cursor = "progress";
  try {
    await task();
  } finally {
    app.busy = false;
    document.body.style.cursor = "";
    document.getElementById("progress").hidden = true;
  }
}

/** Troca o conteúdo sem perder o foco de quem usa teclado ou controle. */
function swap(container, ...nodes) {
  const inside = container.contains(document.activeElement);
  const key = inside ? document.activeElement.dataset.key : null;
  container.replaceChildren(...nodes.flat().filter(Boolean));
  if (!inside) return;
  const same = key && container.querySelector(`[data-key="${CSS.escape(key)}"]:not(:disabled)`);
  (same || focusable(container)[0])?.focus({ preventScroll: true });
}

function picture(url) {
  const placeholder = () => el("div", { class: "icon", "aria-hidden": "true" }, glyph("packs"));
  if (!url) return placeholder();
  const img = el("img", { class: "icon", src: url, alt: "", loading: "lazy" });
  img.addEventListener("error", () => img.replaceWith(placeholder()));
  return img;
}

/* ---------- fundo ---------- */

async function artOf(game) {
  if (!app.art.has(game.id)) {
    app.art.set(game.id, invoke("game_art", { game: game.id }).catch(() => ({})));
  }
  return app.art.get(game.id);
}

let wanted = "";
async function backdrop(game) {
  wanted = game?.id ?? "";
  const box = document.getElementById("backdrop");
  const art = game ? await artOf(game) : {};
  if (wanted !== (game?.id ?? "")) return;
  const url = art.hero || game?.cover || "";
  if (box.dataset.url === url) return;
  box.dataset.url = url;
  const old = [...box.children];
  if (url) {
    const layer = el("div", { class: `art ${art.hero ? "" : "blurred"}` });
    layer.style.backgroundImage = `url("${url.replaceAll('"', "%22")}")`;
    box.append(layer);
    requestAnimationFrame(() => requestAnimationFrame(() => layer.classList.add("shown")));
  }
  setTimeout(() => old.forEach((n) => n.remove()), 600);
}

/* ---------- janelas ---------- */

let closeModal = null;

function modal(title, body, actions) {
  closeModal?.();
  const previous = document.activeElement;
  const close = () => {
    for(const n of [main,document.querySelector("#topbar"),dock()])n.inert=false;
    modalRoot.replaceChildren();
    closeModal = null;
    if (previous?.isConnected) previous.focus({ preventScroll: true });
    if (document.activeElement === document.body) focusFirst();
  };
  const box = el(
    "div",
    { class: "modal", role: "dialog", tabIndex: -1, "aria-label": title, "aria-modal": "true" },
    el("h1", {}, title),
    body,
    el("div", { class: "actions" }, actions(close)),
  );
  modalRoot.replaceChildren(el("div", { class: "overlay" }, box));
  for(const n of [main,document.querySelector("#topbar"),dock()])n.inert=true;
  closeModal = close;
  (focusable(box)[0] || box).focus();
  return close;
}

function confirmBox(title, message, label, onYes) {
  modal(title, el("p", {}, message), (close) => [
    button("Cancelar", close, "ghost"),
    button(label, () => { close(); onYes(); }, "primary"),
  ]);
}

function askText(title, placeholder, label, onText, value = "") {
  const input = el("input", { class: "input", placeholder, maxLength: 64, value });
  const submit = (close) => {
    const value = input.value.trim();
    if (!value) return;
    close();
    onText(value);
  };
  const close = modal(title, input, (c) => [
    button("Cancelar", c, "ghost"),
    button(label, () => submit(c), "primary"),
  ]);
  input.addEventListener("keydown", (e) => e.key === "Enter" && submit(close));
}

/* ---------- navegação ---------- */

const VIEWS = [...document.querySelectorAll("#topbar .nav")].map(n => n.dataset.view);

function show(view) {
  bannerWatch.disconnect();
  if(view!==app.view&&motionAllowed()&&!document.body.classList.contains('opening')){
    main.animate([{opacity:.35,translate:'0 8px'},{opacity:1,translate:'0 0'}],{duration:250,easing:'cubic-bezier(.2,.74,.25,1)'});
  }
  closeModal?.();
  app.view = view;
  document.body.dataset.view = view;
  for (const nav of document.querySelectorAll(".nav")) {
    const selected=nav.dataset.view===(view==="game"?(app.back || "games"):view);
    nav.classList.toggle("active",selected);
    if(selected)nav.setAttribute("aria-current","page");else nav.removeAttribute("aria-current");
  }
  main.scrollTop = 0;
  hints(document.body.classList.contains("using-pad"));
  dockPeek = false;
  if (app.info) renderDock();
  ({ packs: renderPacks, games: renderGames, game: renderGame, friends: renderFriends, settings: renderSettings, me: renderMe })[view]();
}

function goBack() {
  if(closeModal||chatOpen||app.view!=="games")station.play("back");
  if (closeModal) closeModal();
  else if (chatOpen && !chatOpen.panel.hidden) {
    // Primeiro fecha os GIFs; o Voltar seguinte recolhe a conversa.
    chatOpen.gif.click();
    chatOpen.input.focus();
  } else if (chatOpen) collapseChat();
  else if (app.view === "game" && app.panel === "config") leaveConfig();
  // De um jogo aberto pela lista de modpacks, volta para ela.
  else if (app.view !== "games") show((app.view === "game" && app.back) || "games");
}

function changeTab(step) {
  if (closeModal) return;
  station.play("slide");
  const current = VIEWS.indexOf(app.view === "game" ? (app.back || "games") : app.view);
  beforeLeavingConfig(()=>show(VIEWS[(current + step + VIEWS.length) % VIEWS.length]));
}

/* ---------- biblioteca ---------- */

// Os desenhos são constantes locais. Os nomes e dados dos jogos entram como texto.
const glyphs = {
  games:'<rect x="3" y="3" width="4" height="18" rx="1"/><path d="M11 3v18M16 4l5 16M3 8h4"/>',
  friends:'<circle cx="9" cy="8" r="3.7"/><path d="M2 20v-1c0-3 3-5 7-5s7 2 7 5v1M16 4.7a3.6 3.6 0 0 1 0 6.8M18 15c2.3.7 3.8 2 3.8 4v1"/>',
  settings:'<path d="m9 4 .7-2h4.6l.7 2 2 1.2 2.3-.4 2.2 3.8-1.5 1.8v3.2l1.5 1.8-2.2 3.8-2.3-.4-2 1.2-.7 2H9.7L9 20l-2-1.2-2.3.4-2.2-3.8L4 13.6v-3.2L2.5 8.6l2.2-3.8 2.3.4Z"/><circle cx="12" cy="12" r="3.4"/>',
  grid:'<rect x="3" y="3" width="7" height="7" rx="1.4"/><rect x="14" y="3" width="7" height="7" rx="1.4"/><rect x="3" y="14" width="7" height="7" rx="1.4"/><rect x="14" y="14" width="7" height="7" rx="1.4"/>',
  list:'<path d="M8 5h13M8 12h13M8 19h13M3 5h.5M3 12h.5M3 19h.5" stroke-width="2.1"/>',
  plus:'<path d="M12 4v16M4 12h16"/>',
  edit:'<path d="m14.3 5.7 4 4M4 16l12-12q1.8-1.8 3.7 0l.3.3q1.8 1.8 0 3.7L8 20l-5 1Z"/>',
  compass:'<circle cx="12" cy="12" r="9.5"/><path d="M16.6 7.4 14 14l-6.6 2.6L10 10Z" fill="currentColor" fill-opacity=".18"/>',
  packs:"<path d=\"M3 7 12 2l9 5v10l-9 5-9-5Z\" fill=\"currentColor\" fill-opacity=\"0.16\"/><path d=\"M3.4 7 12 12l8.6-5M12 12v9M7.5 4.8l9 5v3.7\" />",
  add:"<path d=\"M3 20v-1.8Q3 14 9.5 14Q16 14 16 18.2V20Z\" fill=\"currentColor\" fill-opacity=\"0.16\"/><circle cx=\"9.5\" cy=\"7.2\" r=\"4\" fill=\"currentColor\" fill-opacity=\".16\"/><path d=\"M19 6v6m-3-3h6\" />",
  user:"<circle cx=\"12\" cy=\"7.4\" r=\"4.1\" fill=\"currentColor\" fill-opacity=\".2\"/><path d=\"M4 20c0-4.2 2.9-6.1 8-6.1s8 1.9 8 6.1H4Z\" fill=\"currentColor\" fill-opacity=\"0.16\"/>",
  accept:"<path d=\"m4.5 12 5.3 5.3L20 6.7\" stroke-width=\"2.3\"/>",
  close:"<path d=\"m6 6 12 12M6 18 18 6\" stroke-width=\"2\"/>",
  more:"<circle cx=\"4.5\" cy=\"12\" r=\"1.65\" fill=\"currentColor\" stroke=\"none\"/><circle cx=\"12\" cy=\"12\" r=\"1.65\" fill=\"currentColor\" stroke=\"none\"/><circle cx=\"19.5\" cy=\"12\" r=\"1.65\" fill=\"currentColor\" stroke=\"none\"/>",
  copy:"<path d=\"M10 8h9q2 0 2 2v10q0 1-2 1h-9q-2 0-2-2v-9q0-2 2-2Z\" fill=\"currentColor\" fill-opacity=\"0.16\"/><path d=\"M5 16H4q-1 0-1-1V5q0-2 2-2h10q1 0 1 1v1\" />",
  send:"<path d=\"M3 9.5 21 3l-6.5 18-3.9-7.6Z\" fill=\"currentColor\" fill-opacity=\"0.16\"/><path d=\"M10.6 13.4 21 3\" />",
  clock:"<circle cx=\"12\" cy=\"12\" r=\"9.2\" fill=\"currentColor\" fill-opacity=\".12\"/><path d=\"M12 6.7V12l3.7 2.3\" />",
  eye:"<path d=\"M1.6 12Q12-4 22.4 12Q12 28 1.6 12Z\" fill=\"currentColor\" fill-opacity=\"0.16\"/><circle cx=\"12\" cy=\"12\" r=\"3.6\" fill=\"currentColor\" stroke=\"none\"/>",
  offline:"<path d=\"M3 3l18 18M8 5.8Q16 3 22 12l-2.8 3.1M16 18.2Q8 21 2 12l2.8-3.1\" />",
  headphones:"<path d=\"M3 15v-3a9 9 0 0 1 18 0v3\" /><path d=\"M3 13q0-1 1-1h2q1.5 0 1.5 1.5V19q0 1.5-1.5 1.5H5q-2 0-2-2ZM21 13q0-1-1-1h-2q-1.5 0-1.5 1.5V19q0 1.5 1.5 1.5h1q2 0 2-2Z\" fill=\"currentColor\" fill-opacity=\"0.35\"/>",
  profile:"<path d=\"M2 6Q2 4 4 4H20Q22 4 22 6V18Q22 20 20 20H4Q2 20 2 18Z\" fill=\"currentColor\" fill-opacity=\"0.16\"/><circle cx=\"8.5\" cy=\"10\" r=\"2.15\" fill=\"currentColor\" stroke=\"none\"/><path d=\"M5.6 15q2.9-3 5.8 0M14.5 9.5H19m-4.5 4H17\" />",
  pad:"<path d=\"M8 5h8c3 0 4 1.9 5 5.6l1 5.7c.5 3.4-2 4.5-4.5 2.1l-2.3-2.3H8.8l-2.3 2.3C4 20.8 1.5 19.7 2 16.3l1-5.7C4 6.9 5 5 8 5Z\" fill=\"currentColor\" fill-opacity=\"0.16\"/><path d=\"M6 10.8h4m-2-2v4\" /><circle cx=\"15.2\" cy=\"11.8\" r=\"1.1\" fill=\"currentColor\" stroke=\"none\"/><circle cx=\"18\" cy=\"9.4\" r=\"1.1\" fill=\"currentColor\" stroke=\"none\"/>",
  info:"<circle cx=\"12\" cy=\"12\" r=\"9.5\" fill=\"currentColor\" fill-opacity=\".12\"/><path d=\"M11 11h1v5.2M10.5 16.2h3\" /><circle cx=\"12\" cy=\"7.4\" r=\"1.25\" fill=\"currentColor\" stroke=\"none\"/>",
  wave:"<path d=\"M2 10v4m4-8v12m4-15v18m4-13v8m4-11v14m4-9v4\" stroke-width=\"2.2\"/>",
  motion:"<path d=\"M8 6.7A8 8 0 1 1 7 16.1\" fill=\"currentColor\" fill-opacity=\"0.16\"/><path d=\"M3.5 7h8M1 12h8M3.5 17h8\" />",
  cinema:"<path d=\"M2.2 6q0-2 2-2h15.6q2 0 2 2v12q0 2-2 2H4.2q-2 0-2-2Z\" fill=\"currentColor\" fill-opacity=\"0.16\"/><path d=\"M10 7.8 16.6 12 10 16.2Z\" stroke=\"none\" fill=\"currentColor\" opacity=\"1\" fill-rule=\"evenodd\"/>",
  play:"<path d=\"M6.2 4.3Q6.2 2.5 7.9 3.5L20 11Q21.5 12 20 13L7.9 20.5Q6.2 21.5 6.2 19.7Z\" stroke=\"none\" fill=\"currentColor\" opacity=\"1\" fill-rule=\"evenodd\"/>",
  ping:"<path d=\"M2 12h4l3-8 4 16 3-10 2 2h4\" />",
  remove:"<path d=\"M3 20q0-6 6-6h1q6 0 6 6Z\" fill=\"currentColor\" fill-opacity=\"0.16\"/><circle cx=\"9.5\" cy=\"7.4\" r=\"3.9\"/><path d=\"M16.5 10H22\" />",
  server:"<path d=\"M3 4h18v6H3ZM3 14h18v6H3Z\" fill=\"currentColor\" fill-opacity=\"0.16\"/><circle cx=\"6.4\" cy=\"7\" r=\"1\" fill=\"currentColor\" stroke=\"none\"/><circle cx=\"6.4\" cy=\"17\" r=\"1\" fill=\"currentColor\" stroke=\"none\"/>",
  inbox:"<path d=\"M2 6.5q0-2 2-2h16q2 0 2 2v11q0 2-2 2H4q-2 0-2-2Z\" fill=\"currentColor\" fill-opacity=\"0.16\"/><path d=\"m3 6 9 7 9-7\" />",
  save:"<path d=\"M3 3h14l4 4v14H3Z\" fill=\"currentColor\" fill-opacity=\"0.16\"/><path d=\"M7 3v6h9V3M7 21v-7h10v7\" />",
  screen:'<path d="M4 9V4h5m6 0h5v5m0 6v5h-5m-6 0H4v-5"/>',
  search:'<circle cx="10.5" cy="10.5" r="7.3"/><path d="m16 16 5.3 5.3"/>',
  star:'<path fill="currentColor" stroke="none" d="M10 1Q11 11 20 13Q11 14 10 24Q8 14 0 13Q8 11 10 1M20 0Q20 4 24 5Q20 6 20 10Q19 6 16 5Q19 4 20 0"/>',
  next:'<path d="m9 5 7 7-7 7"/>', prev:'<path d="m15 5-7 7 7 7"/>',
  arrow:'<path d="M4 12h16m-7-7 7 7-7 7"/>',
  heart:'<path d="M12 21 3.6 12.3C-1.6 6.5 6.5-.3 12 5.8c5.5-6.1 13.6.7 8.4 6.5Z"/>',
  sort:'<path d="M3 6h18M3 12h12M3 18h6"/>',
};
function glyph(key) {
  const svg = document.createElementNS('http://www.w3.org/2000/svg','svg');
  for(const [k,v] of Object.entries({viewBox:'0 0 24 24',fill:'none',stroke:'currentColor','stroke-width':1.8,'stroke-linecap':'round','stroke-linejoin':'round','aria-hidden':'true',class:'glyph '+key})) svg.setAttribute(k,v);
  svg.innerHTML = glyphs[key];
  return svg;
}
for (const n of document.querySelectorAll('[data-icon]')) n.replaceChildren(glyph(n.dataset.icon));
glyphs.folder='<path d="M3 7V5.5Q3 4 4.5 4H9l2.5 3h8Q21 7 21 8.5v10Q21 20 19.5 20h-15Q3 20 3 18.5Z"/>';
glyphs.me=glyphs.user;
for (const n of document.querySelectorAll('.nav')) n.prepend(glyph(n.dataset.view));

const library = { onlyFav:false, order:'az', limit:24, favorites:new Set(), scene:0, layout:'grid', recent:null, compact:false };
try {
  library.recent = localStorage.getItem("rosa:recent");
  library.compact = localStorage.getItem("rosa:compact")==="1";
  if (localStorage.getItem('rosa:layout') === 'list') library.layout = 'list';
  library.favorites = new Set(JSON.parse(localStorage.getItem('rosa:favs') || '[]'));
  library.scene = Number(localStorage.getItem('rosa:scene')) === 1 ? 1 : 0;
} catch {}
function storeLibrary() {
  try {
    localStorage.setItem('rosa:favs',JSON.stringify([...library.favorites]));
    localStorage.setItem('rosa:scene', library.scene);
    localStorage.setItem('rosa:layout', library.layout);
    localStorage.setItem('rosa:compact', library.compact?"1":"0");
  } catch { toast("As preferências só vão durar até você fechar a janela."); }
}
const fold = s => s.normalize('NFD').replace(/[\u0300-\u036f]/g,'').toLowerCase();
const normalizeGame = s => fold(s).replace(/[^\p{L}\p{N}]+/gu,'');
const gameTerms = g => normalizeGame([g.name,g.search,g.loader].join(' '));

function rememberGame(game) {
  if (!game.installed || game.server || !game.supported) return;
  library.recent = game.id;
  try { localStorage.setItem("rosa:recent",game.id); } catch {}
}

function lastProfile(game) {
  try { return localStorage.getItem("profile:"+game.id); } catch { return null; }
}

function gameDetails(game) {
  const profile = game.installed && lastProfile(game);
  if (!profile || !game.supported) return el("small",{class:"clip"},game.supported?game.loader:"Em breve");
  return el("small",{class:"game-detail",title:"Perfil de mods · "+profile},
    glyph("packs"),el("span",{class:"clip"},profile));
}

// A arte é opcional. Sem rede, cada jogo ainda tem uma capa identificável.
function gameCover(game, featured, extra = '') {
  const initial = game.name.trim().split(/\s+/).slice(0,2).map(p => p[0]).join('').toUpperCase();
  const art = el('span', {class:'cover ' + extra, 'aria-hidden':'true'},
    el('span',{class:'monogram'},initial));
  const hue = 194 + [...game.id].reduce((s,c) => (s*31 + c.charCodeAt(0))%126,0);
  art.style.setProperty('--h',hue);
  art.dataset.id = game.id;
  function load(url, cls, fallback, logo) {
    if (!url) return;
    const img = el('img',{class:cls,alt:'',loading:featured?'eager':'lazy',decoding:'async'});
    img.onload = () => {
      art.classList.add('loaded');
      if (!featured && img.naturalHeight >= img.naturalWidth) art.classList.add('portrait-art');
      if (logo) load(logo,'wordmark');
    };
    img.onerror = () => {
      img.remove();
      if (fallback && url !== fallback) load(fallback,cls);
    };
    img.src = url;
    art.append(img);
  }
  if (featured) {
    artOf(game).then(a => {
      load(a.hero || game.cover,'scene',game.cover,a.hero && a.logo);
    });
  } else load(game.cover,'scene');
  return art;
}

function tile(game, big, update) {
  const art = gameCover(game,big);
  const label = big ? 'Gerenciar mods de ' + game.name : 'Abrir ' + game.name;
  const node = el('button',{type:'button',class:'tile', 'data-key':game.id,
      title:label, 'aria-label':label, onclick:()=>openGame(game)},
    art,el('span',{class:'meta'},el('strong',{class:'clip'},game.name),
      gameDetails(game)),big?null:glyph('next'));
  if (!big) return node;
  const play = game.supported && el('button', { type:'button', class:'quick-play',
    'data-key':'play:'+game.id, 'aria-haspopup':'dialog', 'aria-label':'Jogar '+game.name,
    title:'Jogar '+game.name, onclick:()=>quickPlay(game) }, glyph('play'));
  const fav = el('button',{class:'fav',type:'button','data-key':'fav:'+game.id,
    onclick:()=>{
      if(library.favorites.has(game.id)) library.favorites.delete(game.id);
      else library.favorites.add(game.id);
      storeLibrary();
      paint();
      station.play(library.favorites.has(game.id)?"like":"back");
      if (library.favorites.has(game.id) && motionAllowed()) {
        const sparks=el("span",{class:"spark-ring","aria-hidden":"true"},
          Array.from({length:8},(_,i)=>el("i",{style:"--angle:"+(i*45)+"deg"})));
        fav.append(sparks);
        setTimeout(()=>sparks.remove(),650);
      }
      if(library.onlyFav) update();
    }},glyph('heart'));
  function paint(){
    const saved=library.favorites.has(game.id);
    fav.setAttribute('aria-pressed',String(saved));
    fav.title=(saved?'Remover dos favoritos · ':'Favoritar · ')+game.name;
    fav.setAttribute('aria-label',fav.title);
  }
  paint();
  return el('div',{class:'poster'},node,play,fav);
}

const systemMotion=matchMedia('(prefers-reduced-motion: reduce)');
let userPaused=false;
try { userPaused=localStorage.getItem('aster:paused')==='1'; } catch {}
const motionAllowed=()=>!userPaused&&!systemMotion.matches;
// O deslocamento só afeta a arte. Os alvos de clique permanecem fixos.
const depth=(()=>{
  const layers='.profile-banner,.banner,.preview-open,.pack-hero,#splash,.welcome';
  let active,frame=0,amount=1;
  try{const stored=localStorage.getItem('aster:depth');if(['0','1','2'].includes(stored))amount=Number(stored)}catch{}
  function reset(){
    cancelAnimationFrame(frame);
    active?.style.removeProperty('--dx');active?.style.removeProperty('--dy');active=null;
  }
  document.addEventListener('pointermove',e=>{
    if(!motionAllowed()||!amount||e.pointerType==='touch')return;
    const target=e.target.closest(layers);
    if(target!==active)reset();
    if(!target)return;
    active=target;cancelAnimationFrame(frame);
    frame=requestAnimationFrame(()=>{
      const r=target.getBoundingClientRect();
      if(!r.width||!r.height)return;
      const strength=amount===2?1.65:1;
      target.style.setProperty('--dx',((e.clientX-r.left)/r.width-.5)*16*strength+'px');
      target.style.setProperty('--dy',((e.clientY-r.top)/r.height-.5)*10*strength+'px');
    });
  },{passive:true});
  window.addEventListener('blur',reset);
  document.documentElement.addEventListener('pointerleave',reset);
  main.addEventListener('scroll',reset,{passive:true});
  return {reset,get:()=>amount,set:value=>{reset();amount=Number(value);try{localStorage.setItem('aster:depth',value)}catch{}}};
})();

const bannerWatch = new IntersectionObserver(entries => {
  for (const entry of entries) entry.target.classList.toggle('offscreen', !entry.isIntersecting);
});
function syncDecor() {
  document.body.classList.toggle('inactive',document.hidden || !document.hasFocus());
}
document.addEventListener('visibilitychange', syncDecor);
window.addEventListener('focus', syncDecor);
window.addEventListener('blur', syncDecor);
syncDecor();
// Os enfeites em movimento avançam 60 vezes por segundo. Soltos, o navegador
// os redesenha a cada quadro do monitor: a 180 Hz, o triplo do trabalho.
const DECOR = new Set(['drift','glimmer','shoot','twinkle','ribbons','streak','precession']);
let lastPace = performance.now();
function paceDecor() {
  const now = performance.now(), step = Math.min(now - lastPace, 100);
  lastPace = now;
  // Sem foco (o jogo na frente, outra janela em uso), ficam parados.
  const move = document.hasFocus() && !document.hidden && !document.body.classList.contains('preparing');
  for (const animation of document.getAnimations()) {
    if (!DECOR.has(animation.animationName)) continue;
    if (animation.playState !== 'paused') animation.pause();
    if (!move || animation.effect.target.closest('.offscreen')) continue;
    animation.currentTime = (animation.currentTime ?? 0) + step;
  }
}
setInterval(paceDecor, 1000 / 60);
function reflectMotion(){
  depth.reset();
  document.body.classList.toggle("still",!motionAllowed());
  const control=document.querySelector('.scenes .motion');
  if(!control) return;
  control.hidden=systemMotion.matches;
  control.title=userPaused?'Ativar animações':'Pausar animações';
  control.setAttribute('aria-label',control.title);
  control.replaceChildren(glyph(userPaused?'resume':'pause'));
}
glyphs.pause='<path d="M8 5v14M16 5v14" stroke-width="3.4"/>';
glyphs.resume='<path d="M6 4v16l13-8Z" fill="currentColor"/>';
systemMotion.addEventListener('change',reflectMotion);
reflectMotion();

function firmament() {
  const space = el('div',{class:'space'},el('div',{class:'world saturn'}),el('div',{class:'world comet'}));
  const dust = el('div',{class:'stardust'});
  for (let i=0;i<14;i++) {
    dust.append(el('i',{style:'left:' + (5+(i*37.23)%87) + '%;top:' + (6+(i*23.7)%60) +
      '%;animation-delay:-' + (i*.37) + 's;animation-duration:' + (3+i%5*.65) + 's'}));
  }
  return el('div',{class:'sky','aria-hidden':'true'},space,dust,el('div',{class:'meteor'}));
}

glyphs.shrink='<path d="m5 16 7-7 7 7"/>';
glyphs.expand='<path d="m5 8 7 7 7-7"/>';

function banner(installed) {
  const recent = installed.find(g=>g.supported && g.id===library.recent);
  const profile = recent && lastProfile(recent);
  const meta = el("div",{class:"hero-detail"});
  const title = recent ? recent.name : "Biblioteca";
  const copy = el("div",{class:"hero-text"},
    recent ? el("div",{class:"hero-tag"},glyph("clock"),"Acesso recente") : null,
    el("h1",{title},el("span",{class:"clip"},title),recent?null:glyph("star")),meta);
  const hero = el("section",{class:"banner","aria-label":"Biblioteca"},firmament(),copy);
  if (recent) {
    const label = profile || recent.loader;
    meta.append(glyph("packs"),el("span",{class:"clip",title:label},label));
    if (profile) {
      invoke("modpacks").then(packs=>{
        const pack = packs.find(p=>p.game===recent.id && p.profile===profile);
        if (pack && hero.isConnected) meta.append(el("span",{class:"hero-count"},pack.mods+(pack.mods===1?" mod":" mods")));
      }).catch(()=>{});
    }
    const play = pictogram("play","Jogar",()=>quickPlay(recent),"primary",{"aria-haspopup":"dialog"});
    copy.append(el("div",{class:"hero-actions"},play,
      pictogram("modTune","Gerenciar mods",()=>openGame(recent),"manage")));
  } else {
    const total=installed.length;
    meta.append(total ? total+(total===1?" jogo instalado":" jogos instalados") : "Escolha um jogo para começar.");
    copy.append(el("div",{class:"hero-actions"},
      pictogram("plus","Novo modpack",newModpack,"primary"),
      pictogram("compass","Ver catálogo",()=>main.querySelector(".catalog .tile")?.focus(),"manage",
        {hidden:!app.games.some(g=>g.supported&&!g.server&&!g.installed)})));
  }
  const compact=el("button",{class:"hero-compact",type:"button",onclick:()=>{
    library.compact=!library.compact;
    setSize();
    storeLibrary();
  }});
  function setSize() {
    hero.classList.toggle("compact",library.compact);
    compact.title=library.compact?"Expandir destaque":"Recolher destaque";
    compact.setAttribute("aria-label",compact.title);
    compact.setAttribute("aria-expanded",String(!library.compact));
    compact.replaceChildren(glyph(library.compact?"expand":"shrink"));
  }
  hero.append(compact);
  setSize();
  const position = el('span',{class:'scene-position'},
    el('i',{}),el('i',{}),el('span',{class:'sr','aria-live':'polite'}));
  function setScene(){
    hero.dataset.scene = library.scene;
    position.lastChild.textContent = library.scene===0 ? '1 de 2, Saturno' : '2 de 2, Cometa';
  }
  const flip=()=>{library.scene=1-library.scene;setScene();storeLibrary()};
  setScene();
  hero.append(el('div',{class:'scenes',role:'group','aria-label':'Ilustração da biblioteca'},
    el('button',{class:'motion',type:'button',onclick:()=>{
      userPaused=!userPaused;
      try { localStorage.setItem('aster:paused',userPaused?'1':'0'); } catch {}
      reflectMotion();station.motionLabels();
    }}),
    el('button',{type:'button',onclick:flip,'aria-label':'Ilustração anterior'},glyph('prev')),
    position,el('button',{type:'button',onclick:flip,'aria-label':'Próxima ilustração'},glyph('next'))));
  bannerWatch.observe(hero);

  return hero;
}

async function renderGames() {
  backdrop(null);
  if (!app.games.length) {
    swap(main, el("div", { class: "page" }, el("h1", {}, "Procurando seus jogos…"), spinner()));
    try { app.games=await invoke("list_games"); }
    catch(error){
      if(app.view!=='games') return;
      swap(main,el('div',{class:'page'},el('h1',{},'Não deu para carregar os jogos'),el('p',{class:'notice error'},String(error)),button('Tentar de novo',renderGames,'primary')));
      focusFirst();return;
    }
  }
  if(app.view!=='games') return;
  const games=app.games.filter(g=>!g.server);
  const installed=games.filter(g=>g.installed);
  const other=games.filter(g=>g.supported && !g.installed);
  const search=el('input',{type:'search',placeholder:'Buscar jogos','aria-label':'Buscar jogos','aria-keyshortcuts':'Control+k','data-key':'game-search',value:app.gameFilter,
    oninput:()=>{
      app.gameFilter=search.value;library.limit=24;fill();
      const delta=installedHead.getBoundingClientRect().top-main.getBoundingClientRect().top;
      if(delta<=1)main.scrollTop=Math.max(0,main.querySelector(".banner").offsetHeight);
    },
    onkeydown:e=>{if(e.key==='Enter') main.querySelector('.tile')?.focus()}});
  const shelf=el('div',{class:'shelf'}), grid=el('div',{class:'catalog'});
  const layouts=el('div',{class:'layouts',role:'group','aria-label':'Exibição dos jogos instalados'});
  function setLayout(value) {
    library.layout=value;
    shelf.dataset.layout=value;
    for (const control of layouts.children) {
      control.setAttribute('aria-pressed',String(control.dataset.layout===value));
    }
  }
  for (const [value,label] of [['grid','Exibir em grade'],['list','Exibir em lista']]) {
    layouts.append(el('button',{type:'button',title:label,'aria-label':label,'data-layout':value,
      onclick:()=>{setLayout(value);storeLibrary()}},glyph(value)));
  }
  setLayout(library.layout);
  const ownCount=el('span',{class:'total'}), count=el('span',{class:'total'});
  const summary=el('p',{class:'sr','aria-live':'polite','aria-atomic':'true'});
  const fav=el('button',{class:'filter',type:'button','aria-label':'Favoritos',title:'Filtrar jogos instalados por favoritos',onclick:()=>{
    library.onlyFav=!library.onlyFav;fill();
  }},glyph('heart'),'Favoritos');
  const order=el('select',{'aria-label':'Ordenar catálogo',onchange:()=>{library.order=order.value;fill()}},
    el('option',{value:'az'},'Nome (A–Z)'),el('option',{value:'za'},'Nome (Z–A)'));
  order.value=library.order;
  const more=button('Mostrar mais',()=>{
    const index=grid.children.length;
    library.limit+=24;
    fill();
    grid.children[index]?.focus();
  },'more');
  const title=(icon,label,total,option)=>el('div',{class:'section-head'},el('h2',{},glyph(icon),label,total),option);
  const locate = pictogram('folder', 'Localizar jogo', () => locateGame(other), 'filter locate-game',
    { title:'Indicar a pasta de um jogo', 'aria-haspopup':'dialog', 'aria-label':'Localizar jogo' });
  locate.hidden=!other.length;
  fav.hidden=layouts.hidden=!installed.length;
  const searchbox=el('label',{class:'searchbox'},glyph('search'),search,el('kbd',{},'Ctrl K'));
  const tools=el('div',{class:'shelf-tools'},searchbox,locate,fav,layouts);
  const installedHead=title('pad','Instalados',ownCount,tools);
  installedHead.classList.add("shelf-head");
  const restHead=title('compass','Catálogo',count,el('label',{class:'sorting'},glyph('sort'),order));
  const clear=()=>{search.value='';app.gameFilter='';library.onlyFav=false;library.limit=24;fill();search.focus()};
  const noMatch=el('div',{class:'no-match'},glyph('search'),el('h2',{},'Nenhum jogo encontrado'),el('p',{class:'muted'},'Confira o nome ou tente outra parte do título.'),button('Limpar busca',clear,'primary'));
  const cache=new Map();
  function cached(game,big){
    if(!cache.has(game.id))cache.set(game.id,tile(game,big,fill));
    return cache.get(game.id);
  }
  const index=new Map(games.map(g=>[g.id,gameTerms(g)]));
  const updateList=(container,items)=>{
    if(items.length===container.children.length && items.every((item,i)=>container.children[i]===item))return;
    const previous=new Map();
    if(motionAllowed()&&container===shelf){
      for(const item of container.children)previous.set(item,item.getBoundingClientRect());
    }
    swap(container,items);
    if(previous.size)for(const item of items){
      const old=previous.get(item);
      if(!old)continue;
      const box=item.getBoundingClientRect();
      const x=old.left-box.left,y=old.top-box.top;
      if((x||y)&&Math.abs(y)<innerHeight)item.animate([{translate:x+'px '+y+'px'},{translate:'0 0'}],{duration:245,easing:'cubic-bezier(.18,.76,.22,1)'});
    }
  };
  function fill(){
    const query=fold(app.gameFilter.trim());
    const compact=normalizeGame(query);
    const matches=g=>index.get(g.id).includes(compact);
    const own=installed.filter(g=>matches(g)&&(!library.onlyFav||library.favorites.has(g.id)));
    const others=other.filter(matches).sort((a,b)=>a.name.localeCompare(b.name,'pt-BR',{numeric:true})*(library.order==='az'?1:-1));
    const total=own.length+others.length;
    ownCount.textContent=own.length;
    count.textContent=others.length;
    fav.setAttribute('aria-pressed',String(library.onlyFav));
    const inside=shelf.contains(document.activeElement);
    shelf.hidden=!!query&&!own.length&&!library.onlyFav;
    installedHead.querySelector("h2").replaceChildren(glyph(query?"search":"pad"),query?"Resultados":"Instalados",ownCount);
    if(query) ownCount.textContent=total;
    restHead.hidden=grid.hidden=!others.length;
    noMatch.hidden=!(query&&!total&&!library.onlyFav);
    const msg=library.onlyFav
      ? (query?'Nenhum favorito corresponde à busca.':'Marque o coração de um jogo instalado para vê-lo aqui.')
      : (app.info?.steam_found?'Nenhum jogo detectado.':'A Steam não foi encontrada neste PC.');
    const placeholder=()=>el('div',{class:'zero'},glyph(library.onlyFav?'heart':'pad'),
      el('p',{},msg, !library.onlyFav && other.length?' Use “Localizar jogo” para indicar a pasta de instalação.':''),
      library.onlyFav?button('Mostrar todos',()=>fav.click(),'ghost'):null);
    updateList(shelf,own.length?own.map(g=>cached(g,true)):shelf.hidden?[]:[placeholder()]);
    if(inside&&!own.length)fav.focus();
    more.hidden=others.length<=library.limit;
    updateList(grid,others.slice(0,library.limit).map(g=>cached(g,false)));
    summary.textContent=total===1?'1 jogo encontrado':total+' jogos encontrados';
  }
  swap(main,banner(installed),summary,installedHead,shelf,restHead,grid,more,noMatch);
  reflectMotion();
  fill();
  const last=app.game&&main.querySelector('.tile[data-key="'+CSS.escape(app.game.id)+'"]');
  const first=last||main.querySelector('.tile')||search;
  if(!station.open())first.focus({preventScroll:true});
  if(last && last.getBoundingClientRect().bottom>main.getBoundingClientRect().bottom)last.scrollIntoView({block:'nearest'});
}


/* ---------- página do jogo ---------- */

async function openGame(game, back = null, panel = "installed") {
  if (!game.supported) {
    toast(`${game.name} usa ${game.loader}, que o ASTERLINK ainda não suporta.`);
    return;
  }
  app.game = game;
  app.panel = panel;
  app.query = { text: "", sort: "downloads", category: "", page: 0 };
  app.modFilter = "";
  app.modStatus = "all";
  app.profile = lastProfile(game);
  app.back = back;
  show("game");
}

function chooseProfile(name) {
  if (app.profile !== name) {
    app.modFilter = "";
    app.modStatus = "all";
  }
  app.profile = name;
  localStorage.setItem(`profile:${app.game.id}`, name);
}

Object.assign(glyphs, {
  modPlus: '<path d="M5 12h14M12 5v14"/>',
  modUpload: '<path d="M4 15v4q0 1 1 1h14q1 0 1-1v-4M12 15V4m-5 5 5-5 5 5"/>',
  modDownload: '<path d="M4 16v3q0 1 1 1h14q1 0 1-1v-3M12 3v12m-5-5 5 5 5-5"/>',
  modRefresh: '<path d="M20 9a8.5 8.5 0 0 0-15-2L3 10m0-6v6h6M4 15a8.5 8.5 0 0 0 15 2l2-3m0 6v-6h-6"/>',
  modTune: '<path d="M3 7h3m5 0h10M3 17h10m5 0h3"/><circle cx="8.5" cy="7" r="2.5"/><circle cx="15.5" cy="17" r="2.5"/>',
  modTrash: '<path d="M3 6h18M9 6V3h6v3m-10 0 1 14q0 1 1 1h10q1 0 1-1l1-14m-9 4v7m4-7v7"/>',
  modLink: '<path d="M14 4h6v6m0-6L10 14m-1-9H6q-2 0-2 2v11q0 2 2 2h11q2 0 2-2v-3"/>',
  modFile: '<path d="M5 4q0-2 2-2h7l5 5v13q0 2-2 2H7q-2 0-2-2ZM14 2v6h5M9 12h6m-6 4h4"/>',
});

// O atalho e a página do jogo usam a mesma sequência de sincronização e início.
let launching = false;
async function launchGame(game, profile, modded) {
  if (launching || app.busy) return toast("Espere a tarefa atual terminar.");
  launching = true;
  try {
    if (modded) await freshen(game.id, profile);
    const result = window.PREVIA ? true : await call("play", { game: game.id, profile, modded });
    if (result === undefined) return;
    rememberGame(game);
    if (window.PREVIA) return toast("Prévia · "+game.name+(modded?" com o perfil "+profile:" sem mods")+". O jogo não foi iniciado.");
    toast("Abrindo pela Steam…");
    await refreshParty();
    if (app.party.party?.hosting && app.party.note) toast(app.party.note, true);
  } finally {
    launching = false;
  }
}

async function quickPlay(game, selectedProfile) {
  const body = el("div", { class:"quick-body" }, gameCover(game,true), spinner());
  const close = modal("Jogar " + game.name, body, c => [button("Cancelar", c, "ghost")]);
  const names = await call("profiles", {game: game.id});
  if (!body.isConnected) return;
  if (!names?.length) {
    close();
    if (names) openGame(game);
    return;
  }
  const previous = selectedProfile || lastProfile(game);
  const profile = el("select", {class:"input"}, names.map(name =>
    el("option", {value:name, selected:name===previous}, name)));
  body.lastChild.replaceWith(el("label",{class:"field"},"Perfil de mods",profile));
  const start = modded => {
    close();
    if (modded) localStorage.setItem("profile:" + game.id, profile.value);
    launchGame(game, profile.value, modded).finally(()=>{
      if(app.view!=="games" || closeModal) return;
      const old = main.querySelector(".banner");
      if (!old) return;
      const next = banner(app.games.filter(g=>g.installed&&!g.server));
      const restore = old.contains(document.activeElement);
      bannerWatch.unobserve(old);
      old.replaceWith(next);
      reflectMotion();
      const tile=main.querySelector('.poster .tile[data-key="'+CSS.escape(game.id)+'"]');
      tile?.querySelector("small")?.replaceWith(gameDetails(game));
      if (restore) next.querySelector(".primary").focus({preventScroll:true});
    });
  };
  body.nextElementSibling.append(button("Jogar sem mods",()=>start(false)),
    pictogram("play","Jogar com mods",()=>start(true),"primary"));
  profile.focus();
}

async function renderGame() {
  const game = app.game;
  swap(main, spinner());
  backdrop(game);
  const [names, art] = await Promise.all([call("profiles", { game: game.id }), artOf(game)]);
  if (app.view !== "game" || app.game !== game) return;
  if (!names?.length) {
    swap(main, el("div", { class: "panel-recovery" },
      panelEmpty("profile", game.name,
        names ? "Crie um perfil para organizar os mods deste jogo." : "Não foi possível carregar os perfis deste jogo.",
        el("div", { class: "row" },
          button("Voltar", goBack),
          names ? button("Novo perfil", newProfile, "primary") : button("Tentar de novo", renderGame, "primary")))));
    focusFirst();
    return;
  }
  if (!names.includes(app.profile)) chooseProfile(names[0]);
  rememberGame(game);

  const pane = el("section", { class: "pane", id: "pane", "aria-label": "Mods e perfis" });
  const entry = (icon, label, onclick, extra = {}, detail) =>
    el(
      "button",
      { type: "button", onclick, "data-key": label, ...extra, class: `entry ${extra.class || ""}` },
      // refreshParty atualiza o texto do primeiro filho.
      el("span", { class: "entry-label" }, label,
        detail ? el("small", { class: "clip", title: detail }, detail) : null),
      glyph(icon),
    );
  const panel = (id, icon, label, detail) =>
    entry(
      icon,
      label,
      () => beforeLeavingConfig(()=>selectGamePanel(id)),
      { "data-panel": id, "aria-controls": "pane" },
      detail,
    );
  const play = (modded) => () => launchGame(game, app.profile, modded);
  const switcher = el("select",{class:"input","data-key":"switch-profile","aria-label":"Perfil ativo",
    title:app.profile,onchange:()=>{
      const name=switcher.value;
      switcher.value=app.profile;
      if(app.busy || launching) {
        return toast("Aguarde o fim da tarefa para trocar de perfil.");
      }
      beforeLeavingConfig(async()=>{
        chooseProfile(name);
        app.configFile=null;
        if(app.panel==="config") app.panel="installed";
        await renderGame();
        main.querySelector('[data-key="switch-profile"]')?.focus({preventScroll:true});
      });
    }},names.map(n=>el("option",{value:n,selected:n===app.profile},n)));

  const title = el("h1", {}, game.name);
  if (art.logo) {
    const logo = el("img", { alt: game.name, onerror: () => { title.textContent = game.name; } });
    title.replaceChildren(logo);
    logo.src = art.logo;
  }
  swap(
    main,
    el(
      "div",
      { class: "launcher" },
      el(
        "div",
        { class: "menu", role: "group", "aria-label": game.name },
        el(
          "div",
          { class: "title-art", "data-game": game.id },
          title,
          el(
            "div",
            { class: "row" },
            el("span", { class: "chip" }, game.loader),
            game.installed
              ? el("span", { class: "chip on" }, "Instalado")
              : el("span", { class: "chip warn" }, "Não encontrado"),
          ),
        ),
        el("label",{class:"active-profile"},el("span",{},glyph("packs"),"Perfil ativo"),switcher),
        game.installed
          ? entry("play", "Jogar com mods", play(true), { class: "play" })
          : entry("folder", "Escolher pasta do jogo", () => pickFolder(game), { class: "locate" }),
        entry("pad", "Jogar sem mods", play(false), { disabled: !game.installed }),
        entry("add", app.party.party ? "Party" : "Criar party", partyFromGame, { disabled: !game.installed, "data-party-entry": "" }),
        panel("installed", "packs", "Meus mods"),
        panel("browse", "search", "Buscar mods"),
        panel("profile", "profile", "Gerenciar perfis"),
        entry("friends", "Modpacks dos amigos", packsDialog),
        entry("prev", app.back === "packs" ? "Voltar aos modpacks" : app.back==="friends"?"Voltar aos amigos":"Voltar à biblioteca", goBack, { class: "game-back" }),
      ),
      pane,
    ),
  );
  renderPanel();
  main.querySelector(game.installed ? ".entry.play" : ".entry.locate")?.focus({ preventScroll: true });
}

function selectGamePanel(id) {
  app.panel = id;
  renderPanel();
  if (matchMedia("(max-width: 760px)").matches) {
    document.getElementById("pane").scrollIntoView({ block: "start" });
  }
}

function renderPanel() {
  if (app.view !== "game") return;
  const pane = document.getElementById("pane");
  if (!pane) return;
  const selected = app.panel === "config" ? "installed" : app.panel;
  for (const entry of main.querySelectorAll(".menu [data-panel]")) {
    const current = entry.dataset.panel === selected;
    entry.classList.toggle("current", current);
    entry.setAttribute("aria-pressed", String(current));
  }
  if (pane.dataset.panel !== app.panel) {
    pane.dataset.panel = app.panel;
    pane.scrollTop = 0;
    if (app.panel !== "browse" && !pane.contains(document.activeElement)) swap(pane, spinner());
  }
  ({ installed: renderInstalled, browse: renderBrowse, profile: renderProfile, config: renderConfig })[app.panel]();
}

const paneHead = (title, ...actions) =>
  el("div", { class: "pane-head" }, el("h2", {}, title), el("div", { class: "row" }, actions));

const panelSearch = (input) => el("label", { class: "mod-search" }, glyph("search"), input);
const panelCount = (label, count) => el("span", { class: "panel-count" }, label, el("span", {}, String(count)));
const panelEmpty = (icon, title, message, action) =>
  el("div", { class: "empty panel-empty" }, glyph(icon),
    el("strong", {}, title), el("p", {}, message), action);

function panelError(pane) {
  swap(pane, panelEmpty("info", "Não foi possível carregar este painel",
    "Tente novamente em alguns instantes.", button("Tentar de novo", renderPanel, "primary")));
}

async function renderProfile() {
  const pane = document.getElementById("pane");
  const game = app.game;
  const [names, info] = await Promise.all([
    call("profiles", { game: game.id }),
    call("profile_info", { game: game.id, profile: app.profile }),
  ]);
  if (app.panel !== "profile" || !pane?.isConnected) return;
  if (!names || !info) return panelError(pane);
  app.shown = JSON.stringify([names, info]);
  const share = el("input", {
    type: "checkbox",
    class: "switch",
    checked: info.shared,
    "data-key": "share",
    onchange: async () => {
      await call("set_shared", { game: game.id, profile: app.profile, shared: share.checked });
      renderProfile();
    },
  });
  swap(
    pane,
    paneHead(panelCount("Perfis", names.length), pictogram("modPlus", "Novo perfil", newProfile, "primary"), pictogram("modDownload", "Importar código", importCode)),
    el(
      "div",
      { class: "list profiles" },
      names.map((name) =>
        el(
          "div",
          { class: name === app.profile ? "item selected" : "item" },
          glyph("profile"),
          el("div", { class: "grow name" }, name),
          name === app.profile
            ? el("span", { class: "chip on" }, glyph("accept"), "Em uso")
            : button("Usar", () => { chooseProfile(name); renderGame(); }, "", { "data-key": `use:${name}`, "aria-label": `Usar perfil ${name}` }),
        ),
      ),
    ),
    el("h2", {}, `Perfil “${app.profile}”`),
    el("label", { class: "row share-profile" },
      el("span", { class: "grow" }, "Compartilhar com amigos",
        el("span", { class: "muted small" }, "Quem seguir este perfil receberá as mesmas versões e configurações dos mods.")), share),
    info.follow ? null : communityBlock(game.id, info),
    el(
      "div",
      { class: "row profile-actions" },
      pictogram("folder", "Abrir pasta", () => call("open_folder", { game: game.id, profile: app.profile })),
      button("Renomear", () => renameProfile(game.id, app.profile, (to) => { app.profile = to; renderGame(); })),
      button("Duplicar", () => duplicatePack(game.id, app.profile, (to) => { chooseProfile(to); renderGame(); })),
      button("Exportar código", () => exportPack(game.id, app.profile)),
      button("Apagar perfil", () => deletePack(game.id, app.profile, () => { app.profile = null; renderGame(); }), "danger"),
    ),
    el("h2", {}, "Pasta do jogo"),
    el("div", { class: "row game-path" },
      el("span", { class: "muted small" }, game.dir || "Pasta não encontrada."),
      pictogram("folder", "Escolher pasta do jogo", () => pickFolder(game))),
  );
}

/** Quem pode pôr e tirar mods do meu modpack. */
function communityBlock(game, info) {
  const profile = app.profile;
  const names = app.net.friends.filter((f) => info.members.includes(f.id)).map((f) => f.name);
  const on = info.shared && names.length > 0;
  const zips = info.accept_files ? ", inclusive .zip," : "";
  return el(
    "div",
    { class: "community" },
    el("h3", {}, "Modpack comunitário"),
    el("p", { class: "muted small" }, on
      ? `${names.join(", ")} ${names.length > 1 ? "podem" : "pode"} pôr e tirar mods${zips} e mudar as configurações deles. O que pedirem é aplicado aqui com o app aberto e o jogo fechado.`
      : "Convide amigos para pôr e tirar mods junto com você."),
    button(on ? "Mudar convidados" : "Convidar amigos", () => inviteDialog(game, profile, info), "", { "data-key": "community" }),
  );
}

function inviteDialog(game, profile, info) {
  const trouble = serverTrouble();
  if (trouble || !app.net.friends.length) return toast(trouble || "Nenhum amigo ainda. Adicione pessoas na aba Amigos.", true);
  const rows = app.net.friends.map((friend) => {
    const box = el("input", { type: "checkbox", class: "switch", checked: info.members.includes(friend.id), "data-key": `member:${friend.id}` });
    return { friend, box, row: el("label", { class: "row" }, box, friend.name) };
  });
  const files = el("input", { type: "checkbox", class: "switch", checked: info.accept_files, "data-key": "community-files" });
  modal(
    "Modpack comunitário",
    el(
      "div",
      { class: "field" },
      el("p", { class: "muted small" }, "Quem for marcado pode pôr e tirar mods e mudar as configurações deles. Os outros amigos continuam só acompanhando. Quem ainda não segue este modpack precisa clicar em Seguir."),
      rows.map((r) => r.row),
      el("label", { class: "notice row" }, files, el("span", { class: "grow" }, "Aceitar .zip dos convidados: mods de fora da Thunderstore, que vêm do PC deles. São programas que vão rodar no seu PC.")),
    ),
    (close) => [
      button("Cancelar", close, "ghost"),
      button("Salvar", async () => {
        const members = rows.filter((r) => r.box.checked).map((r) => r.friend.id);
        close();
        await call("set_community", { game, profile, members, files: files.checked });
        if (app.view === "packs") renderPacks();
        else renderPanel();
      }, "primary", { "data-key": "community-save" }),
    ],
  );
}

function locateGame(games) {
  const sorted = [...games].sort((a,b)=>a.name.localeCompare(b.name,"pt-BR"));
  const list = el("div", {class:"locate-list"});
  const input = el("input", {class:"input", type:"search", placeholder:"Buscar jogo pelo nome",
    "aria-label":"Buscar jogo pelo nome", value:app.gameFilter});
  const body = el("div",{class:"locate-body"},
    el("p",{class:"muted"},"Escolha um jogo e indique a pasta onde ele está instalado."),panelSearch(input),list);
  const close = modal("Localizar jogo",body,c=>[button("Cancelar",c,"ghost")]);
  const draw = () => {
    const term = normalizeGame(input.value);
    const items = sorted.filter(g=>gameTerms(g).includes(term));
    list.replaceChildren(...items.map(game=>el("button",{type:"button",class:"tile",
      onclick:()=>{close();pickFolder(game)}},gameCover(game,false),el("strong",{class:"grow clip"},game.name),glyph("folder"))));
    if(!items.length) list.append(el("p",{class:"muted"},"Nenhum jogo encontrado. Tente outro nome."));
  };
  input.addEventListener("input",draw);
  input.addEventListener("keydown",e=>{if(e.key==="Enter")list.querySelector("button")?.focus()});
  draw();
}

async function pickFolder(target) {
  if (!(await call("set_game_dir", { game: target.id }))) return;
  app.games = (await call("list_games")) || app.games;
  const game = app.games.find(g=>g.id===target.id);
  if (app.view==="games") {
    app.gameFilter="";
    library.onlyFav=false;
    app.game=game;
    bannerWatch.disconnect();
    renderGames();
  } else if(app.view==="game" && app.game.id===target.id) {
    app.game = game || app.game;
    renderGame();
  } else if(app.view==="packs"){
    renderPacks();
  }
}

function newProfile() {
  askText("Novo perfil", "Nome do perfil", "Criar", async (name) => {
    const created = await call("create_profile", { game: app.game.id, name });
    if (created !== undefined) {
      chooseProfile(created);
      renderGame();
    }
  });
}

function renameProfile(game, name, done) {
  askText("Renomear modpack", "Nome do modpack", "Renomear", async (to) => {
    const renamed = await call("rename_profile", { game, name, to });
    if (renamed === undefined) return;
    if (localStorage.getItem(`profile:${game}`) === name) localStorage.setItem(`profile:${game}`, renamed);
    done(renamed);
  }, name);
}

/* ---------- seus modpacks ---------- */

/** `fresh`: dados novos para a tela já aberta, que troca sem o carregando. */
async function renderPacks(fresh) {
  // Renomear e duplicar passam o novo nome, só a atualização em segundo plano passa os dados.
  if (!Array.isArray(fresh)) fresh = null;
  backdrop(null);
  const page = (...content) =>
    el("div", { class: "space-page modpacks" },
      pageTitle("Modpacks",pictogram("modDownload","Importar código",importPack,"",{"data-key":"import-pack"}),
        pictogram("plus", "Novo modpack", newModpack, "primary", { "data-key": "new-pack" })),
      ...content);
  if (!fresh) swap(main, page(spinner()));
  if (!app.games.length) app.games = (await call("list_games")) || [];
  const [packs, invites] = fresh || (await Promise.all([call("modpacks"), call("community_invites")]));
  if (app.view !== "packs") return;
  if (!packs) {
    swap(main, page(panelEmpty("info","Não foi possível carregar os modpacks","Confira a conexão e tente novamente.",
      button("Tentar de novo",()=>renderPacks(),"primary"))));
    return;
  }
  app.shown = JSON.stringify([packs, invites]);
  const games = new Map(app.games.map((game) => [game.id, game]));
  const sorted = packs
    .filter((pack) => games.has(pack.game))
    .sort((a, b) =>
      games.get(a.game).name.localeCompare(games.get(b.game).name) || a.profile.localeCompare(b.profile));
  const invited = (invites || []).filter((invite) => games.has(invite.game));
  const shared = sorted.filter((pack) => pack.community).length + invited.length;
  if (!sorted.length && !invited.length) {
    swap(main, page(el("div", {class:"no-match"}, glyph("packs"), el("h2", {}, "Nenhum modpack ainda"),
      el("p", {}, "Crie um modpack ou abra um jogo na Biblioteca e instale seu primeiro mod."),
      pictogram("games","Ir para a Biblioteca",()=>show("games")))));
    return;
  }
  const choices = [...new Set([...sorted,...invited].map(p=>p.game))];
  if (!choices.includes(app.packGame)) app.packGame=null;
  const list=el("div",{class:"pack-picker",role:"group","aria-label":"Selecionar modpack"});
  const detail=el("section",{class:"pack-detail","aria-label":"Detalhes do modpack"});
  const summary=el("span",{class:"sr",role:"status"});
  const search=el("input",{class:"input",type:"search","data-key":"pack-search",value:app.packFilter,
    placeholder:"Buscar modpack ou jogo","aria-label":"Buscar modpack ou jogo","aria-keyshortcuts":"Control+k",
    oninput:()=>{app.packFilter=search.value;draw()},
    onkeydown:e=>{if(e.key==="Enter")list.querySelector("button")?.focus()}});
  const selector=el("select",{class:"input game-picker","data-key":"filter-game","aria-label":"Filtrar por jogo",
    onchange:()=>{app.packGame=selector.value||null;draw()}},
    el("option",{value:""},"Todos os jogos"),
    choices.map(id=>el("option",{value:id,selected:app.packGame===id},games.get(id).name)));
  const tabs=el("div",{class:"segments",role:"group","aria-label":"Tipo de modpack"});
  for(const [label,n] of [["Todos",sorted.length+invited.length],["Comunitários",shared]]){
    tabs.append(el("button",{type:"button",onclick:()=>{app.packCommunity=label!=="Todos";draw()}},label,el("b",{},String(n))));
  }
  const rows=[...invited.map(pack=>({pack,invitation:true})),...sorted.map(pack=>({pack,invitation:false}))];
  const recent=rows.findIndex(r=>!r.invitation&&r.pack.game===library.recent&&r.pack.profile===lastProfile(games.get(r.pack.game)));
  if(recent>invited.length)rows.splice(invited.length,0,...rows.splice(recent,1));
  const keys=new Map();
  for(const row of rows){
    const {pack,invitation}=row;
    const game=games.get(pack.game);
    const key=invitation?"invite:"+pack.friend+":"+pack.slot:pack.game+"/"+pack.profile;
    const tile=el("button",{class:"pack-option",type:"button","data-key":"choose:"+key,"aria-controls":"pack-detail",
      onclick:()=>pick(row),title:pack.profile+" · "+game.name},
      packCover(game),
      el("span",{class:"grow"},el("strong",{class:"clip"},pack.profile),el("small",{class:"clip"},game.name),
        el("span",{class:"line-facts"},invitation?"Convite":modAmount(pack.mods),
          pack.community?glyph("friends"):null)),
      glyph("next"));
    keys.set(row,{key,tile,game});
  }
  detail.id="pack-detail";
  function pick(row){
    const {key,game}=keys.get(row);
    app.selectedPack=key;
    for(const [item,entry] of keys)entry.tile.setAttribute("aria-pressed",String(item===row));
    swap(detail,packDetails(row.pack,game,row.invitation));
    detail.scrollTop=0;
  }
  function draw(){
    for(const [i,tab] of [...tabs.children].entries())tab.setAttribute("aria-pressed",String(!!i===!!app.packCommunity));
    const found=rows.filter(({pack,invitation})=>
      (!app.packCommunity||invitation||pack.community)&&(!app.packGame||pack.game===app.packGame)&&
      matches(app.packFilter,pack.profile,games.get(pack.game).name,pack.name));
    summary.textContent=found.length===1?"1 modpack":found.length+" modpacks";
    list.hidden=!found.length;
    swap(list,found.map(row=>keys.get(row).tile));
    if(!found.length){
      swap(detail,panelEmpty("search","Nenhum modpack encontrado",app.packCommunity&&!shared?
        "Para criar um modpack comunitário, abra Mais opções e convide amigos.":"Tente outro nome ou escolha outro jogo.",
        button("Limpar filtros",()=>{app.packFilter=search.value=selector.value="";app.packGame=null;app.packCommunity=false;draw();search.focus()})));
      return;
    }
    const current=found.find(r=>keys.get(r).key===app.selectedPack) || found[0];
    pick(current);
  }
  const tools=el("div",{class:"collection-tools"},panelSearch(search),tabs,selector,summary);
  const workspace=el("div",{class:"collection"},list,detail);
  swap(main,page(tools,workspace));
  draw();
  const current=list.querySelector('[aria-pressed=true]');
  if(current && list.scrollHeight>list.clientHeight)list.scrollTop=Math.max(0,current.offsetTop-list.clientHeight/3);
}

/** A mesma capa da Biblioteca, com alternativa local. */
function packCover(game) {
  return gameCover(game,true,'pack-cover');
}
function modAmount(n){return n+(n===1?" mod":" mods")}
function pageTitle(label,...actions){
  return el("div",{class:"page-title"},el("h1",{},label,glyph("star")),el("div",{class:"page-actions"},actions));
}
function selectCreatedPack(game,name){
  app.packFilter=""; app.packCommunity=false;
  app.selectedPack=game.id+"/"+name;
  renderPacks();
}

function packDetails(pack,game,invitation){
  const key=game.id+"/"+pack.profile;
  const open=()=>openPack(game,pack.profile);
  const title=el("h2",{title:pack.profile},pack.profile);
  const actions=el("div",{class:"pack-actions"});
  const tags=el("div",{class:"pack-kicker"},glyph(invitation||pack.community?"friends":"packs"),
    invitation?"Convite":pack.community?"Comunitário":pack.follows?"Seguindo":pack.shared?"Compartilhado":"Pessoal");
  const hero=el("div",{class:"pack-hero"},el('div',{class:'pack-scene'},gameCover(game,true)),el("div",{class:"pack-heading"},tags,title,
    el("p",{},game.name," · ",modAmount(pack.mods)),actions));
  if(invitation){
    const friend={id:pack.friend,name:pack.name};
    actions.append(pictogram("add","Seguir modpack",()=>followPack(friend,{slot:pack.slot,game_id:pack.game,profile:pack.profile,mods:pack.mods}),"primary"));
    return el("div",{class:"pack invite"},hero,el("p",{class:"collaborators"},pack.name+" convidou você para editar este modpack."));
  }
  actions.append(pictogram("modTune","Gerenciar mods",open,"primary",{"data-key":"open:"+key}),
    game.installed&&game.supported?pictogram("play","Jogar",()=>quickPlay(game,pack.profile),"",{"data-key":"launch:"+key}):
      pictogram("folder","Localizar jogo",()=>pickFolder(game)),
    iconAction("edit","Renomear "+pack.profile,()=>renameProfile(game.id,pack.profile,name=>selectCreatedPack(game,name)),"rename:"+key),
    iconAction("more","Mais opções de "+pack.profile,()=>packMenu(pack,game),"more:"+key));
  const members=[pack.follows?"Seguindo "+pack.follows:"",pack.members?.length?"Com "+pack.members.join(", "):""].filter(Boolean);
  const contents=el("div",{class:"pack-contents"},spinner());
  const box=el("article",{class:"pack"},hero,
    members.length?el("p",{class:"collaborators"},glyph("friends"),members.join(" · ")):null,
    el("div",{class:"contents-head"},el("h3",{},"Mods incluídos"),
      pack.follows&&!pack.community?null:pictogram("plus","Adicionar mods",()=>openPack(game,pack.profile,"browse"),"ghost",{"data-key":"add-mods:"+key})),contents);
  invoke("installed",{game:game.id,profile:pack.profile}).then(mods=>{
    if(!box.isConnected)return;
    const rows=mods.map(m=>el("div",{class:"pack-mod"},picture(m.icon),
      el("div",{class:"grow"},el("strong",{class:"clip",title:m.full_name},(m.name||m.full_name).replaceAll("_"," ")),
        el("small",{class:"clip"},m.owner?m.owner+" · ":"",m.version)),
      el("span",{class:m.enabled?"enabled":"disabled"},m.enabled?"Ativo":"Inativo")));
    contents.replaceChildren(...(rows.length?rows:[el("p",{class:"muted"},"Use “Adicionar mods” para montar este modpack.")]));
  }).catch(()=>contents.replaceChildren(el("p",{class:"muted"},"Não foi possível listar os mods."),button("Tentar de novo",renderPacks)));
  return box;
}

function importPack(){
  const usable=app.games.filter(g=>g.supported&&!g.server).sort((a,b)=>Number(b.installed)-Number(a.installed)||a.name.localeCompare(b.name));
  if(!usable.length)return toast("Nenhum jogo compatível encontrado.",true);
  const game=el("select",{class:"input"},usable.map(g=>el("option",{value:g.id,selected:g.id===app.packGame},g.name)));
  const code=el("input",{class:"input",placeholder:"Cole o código aqui",maxLength:128,spellcheck:false});
  const submit=pictogram("modDownload","Importar",()=>working(async()=>{
    const target=usable.find(g=>g.id===game.value);
    const value=code.value.trim();
    if(!value)return;
    submit.disabled=true;
    const result=await call("import_code",{game:target.id,code:value});
    submit.disabled=false;
    if(!result)return;
    report(result,"Modpack");
    if(!code.isConnected)return;
    close();app.packGame=null;app.packFilter="";app.packCommunity=false;
    openPack(target,result.profile);
  }),"primary",{disabled:true});
  const close=modal("Importar modpack",el("div",{class:"pack-fields"},
    el("label",{class:"field"},"Jogo",game),el("label",{class:"field"},"Código do r2modman ou ASTERLINK",code),
    window.PREVIA?button("Usar código de exemplo",()=>{code.value="DEMO-AVENTURA";submit.disabled=false;code.focus()}):null,
    el("p",{class:"muted small"},window.PREVIA?"O código cria uma cópia simulada nesta prévia.":"O pacote será importado em um novo perfil. Use apenas códigos de fontes confiáveis.")),
    c=>[button("Cancelar",c,"ghost"),submit]);
  code.oninput=()=>submit.disabled=!code.value.trim();
  code.onkeydown=e=>{if(e.key==="Enter")submit.click()};
  code.focus();
}

/** Abre o jogo já no modpack; o Voltar retorna à lista. */
function openPack(game, profile, panel) {
  app.selectedPack=game.id+"/"+profile;
  localStorage.setItem(`profile:${game.id}`, profile);
  openGame(game, "packs", panel);
}

function packMenu(pack, game) {
  const choose = (close, action) => () => {
    close();
    action();
  };
  let close = () => {};
  const list = el("div", { class: "choices" });
  close = modal(pack.profile, list, (c) => [button("Fechar", c, "ghost")]);
  const invite = async () => {
    const info = await call("profile_info", { game: pack.game, profile: pack.profile });
    if (!info) return;
    inviteDialog(pack.game, pack.profile, info);
  };
  list.append(
      pack.follows ? "" : pictogram("add", "Convidar amigos", choose(close, invite), "", { "data-key": "pack-invite" }),
      pictogram("copy", "Duplicar", choose(close, () => duplicatePack(pack.game, pack.profile, name=>selectCreatedPack(game,name)))),
      pictogram("modUpload", "Exportar código", choose(close, () => exportPack(pack.game, pack.profile))),
      pictogram("modTrash", "Apagar", choose(close, () => deletePack(pack.game, pack.profile, renderPacks)), "danger"),
  );
  list.querySelector("button").focus();
}

/** Um código do r2modman, para quem não usa o ASTERLINK. */
function exportPack(game, profile) {
  confirmBox(
    "Exportar código",
    `A lista de mods e as configurações de "${profile}" vão para o servidor da Thunderstore. Quem tiver o código consegue baixar.`,
    "Gerar código",
    () =>
      working(async () => {
        const made = await call("export_code", { game, profile });
        if (!made) return;
        const field = el("input", { class: "input", style: "width:100%", readOnly: true, value: made.code, "aria-label": "Código do modpack", onfocus: (e) => e.target.select() });
        const left = [
          made.local ? `${made.local} mod(s) de fora da Thunderstore ficaram de fora.` : "",
          made.skipped ? `${made.skipped} arquivo(s) de configuração grandes demais ficaram de fora.` : "",
        ].filter(Boolean).join(" ");
        modal("Código pronto",
          el("div", { class: "field" },
            el("p", { class: "muted small" }, "Quem usa o r2modman ou o ASTERLINK cola em “Importar código”."),
            field,
            left ? el("p", { class: "notice" }, left) : null),
          (close) => [button("Fechar", close, "ghost"), button("Copiar", () => copyText(field), "primary")]);
      }),
  );
}

function duplicatePack(game, profile, done) {
  return working(async () => {
    const created = await call("copy_profile", { game, profile });
    if (!created) return;
    toast(`Cópia criada: "${created}".`);
    done(created);
  });
}

function deletePack(game, profile, done) {
  confirmBox("Apagar modpack", `Apagar "${profile}" e todos os mods dele?`, "Apagar", () =>
    working(async () => {
      if ((await call("delete_profile", { game, name: profile })) === undefined) return;
      if (localStorage.getItem(`profile:${game}`) === profile) localStorage.removeItem(`profile:${game}`);
      done();
    }),
  );
}

/** Cria um modpack vazio e leva direto para a busca de mods. */
function newModpack() {
  const usable = app.games.filter((g) => g.supported)
    .sort((a, b) => b.installed - a.installed || a.name.localeCompare(b.name));
  if (!usable.length) return toast("Nenhum jogo com suporte a mods foi encontrado.", true);
  const chosen = usable.find((g) => g.id === app.packGame) || usable[0];
  const select = el("select", { class: "input", "aria-label": "Jogo" },
    usable.map((g) => el("option", { value: g.id, selected: g === chosen }, g.installed ? g.name : `${g.name} (não encontrado)`)));
  const name = el("input", { class: "input", placeholder: "Ex. Aventura em grupo", maxLength: 64 });
  const create = async (close) => {
    const typed = name.value.trim();
    if (!typed) return name.focus();
    const game = usable.find((g) => g.id === select.value);
    close();
    const created = await call("create_profile", { game: game.id, name: typed });
    if (created !== undefined) {
      app.packFilter="";app.packGame=null;app.packCommunity=false;
      openPack(game, created, "browse");
    }
  };
  const fields = el("div", { class: "pack-fields" },
    el("label", { class: "field" }, "Jogo", select),
    el("label", { class: "field" }, "Nome do modpack", name));
  const close = modal("Novo modpack", fields, (c) => [
    button("Cancelar", c, "ghost"),
    button("Criar", () => create(c), "primary"),
  ]);
  name.addEventListener("keydown", (e) => e.key === "Enter" && create(close));
  name.focus();
}

function report(result, what) {
  toast(result.installed ? `${what}: ${result.installed} mod(s) instalado(s).` : "Já estava tudo em dia.");
  if (result.missing.length) toast(`Não encontrados na Thunderstore: ${result.missing.join(", ")}`, true);
}

function importCode() {
  askText("Importar código do r2modman", "Cole o código aqui", "Importar", (code) =>
    working(async () => {
      toast("Baixando o perfil...");
      const result = await call("import_code", { game: app.game.id, code });
      if (!result) return;
      chooseProfile(result.profile);
      report(result, `Perfil "${result.profile}"`);
      app.panel = "installed";
      renderGame();
    }),
  );
}

async function renderInstalled() {
  const pane = document.getElementById("pane");
  const [game, profile] = [app.game.id, app.profile];
  const [mods, info] = await Promise.all([
    call("installed", { game, profile }),
    call("profile_info", { game, profile }),
  ]);
  if (app.panel !== "installed" || app.profile !== profile || !pane?.isConnected) return;
  if (!mods || !info) return panelError(pane);
  app.shown = JSON.stringify([mods, info]);
  const follow = info.follow;
  // Perfil de amigo é só para ver, a não ser que eu tenha sido convidado.
  const fixed = Boolean(follow) && !follow.community;

  const local = () =>
    working(async () => {
      const name = await call("install_local", { game, profile });
      if (name) {
        toast(`${name} instalado.`);
        renderInstalled();
      }
    });
  const zipAllowed = !follow || follow.files;
  const localButton = pictogram("modUpload", "Instalar .zip", () =>
    confirmBox(
      "Mod de fora da Thunderstore",
      follow
        ? `Um mod é um programa que vai rodar no seu PC e no de ${follow.owner_name}. Só instale arquivos de quem você confia.`
        : "Um mod é um programa que vai rodar no seu PC. Só instale arquivos de quem você confia.",
      "Escolher arquivo",
      local,
    ),
  );
  const banner = follow ? followBanner(game, profile, follow) : null;
  const configs = pictogram("modTune", "Configurações dos mods", () => {
    app.configFile = null;
    selectGamePanel("config");
  }, "", { "data-key": "configs" });
  if (!mods.length) {
    swap(
      pane,
      paneHead("Meus mods", configs, zipAllowed ? localButton : null),
      banner,
      panelEmpty("packs", "Este perfil ainda não tem mods",
        !follow ? `Encontre mods para ${app.game.name} na Thunderstore.` : follow.synced ? "O modpack do seu amigo não tem mods." : "Os mods aparecerão após a primeira sincronização.",
        !follow ? pictogram("search", "Buscar mods", () => {
          selectGamePanel("browse");
          pane.querySelector('[data-key="mod-search"]')?.focus();
        }, "primary", { "data-key": "browse-empty" }) : null),
    );
    return;
  }

  const updates = fixed ? 0 : mods.filter((m) => m.update && !m.held).length;
  // Convidado de um dono com versão antiga só vê o estado.
  const canToggle = !follow || (follow.community && follow.toggles);
  const hasProblem = (m) => m.missing.length > 0 || m.disabled.length > 0;
  const affected = mods.filter(hasProblem);
  const modNames = (list) => list.map((n) => n.slice(n.indexOf("-") + 1).replaceAll("_", " ")).join(", ");
  // Só percorre as dependências ao abrir uma confirmação, não a cada tecla da busca.
  const dependantsOf = (mod) => mods.filter(
    (m) => m.full_name !== mod.full_name && m.dependencies.some((d) => d.startsWith(`${mod.full_name}-`)),
  );
  const dependWarning = (amount, mod) => amount === 1
    ? `1 mod depende de ${mod.full_name} e pode parar de funcionar.`
    : `${amount} mods dependem de ${mod.full_name} e podem parar de funcionar.`;
  const setEnabled = async (names, enabled) => {
    for (const fullName of names) await call("set_enabled", { game, profile, fullName, enabled });
    renderInstalled();
  };
  const problemLine = (mod) => {
    if (!hasProblem(mod)) return null;
    const { missing, disabled } = mod;
    return el(
      "div",
      { class: "mod-problem" },
      disabled.length
        ? el("span", {}, `Precisa de ${modNames(disabled)}, que ${disabled.length === 1 ? "está desligado" : "estão desligados"}.`)
        : null,
      disabled.length && canToggle
        ? button(disabled.length === 1 ? `Ligar ${modNames(disabled)}` : "Ligar todos", () => setEnabled(disabled, true), "", { "data-key": `fix-enable:${mod.full_name}` })
        : null,
      missing.length
        ? el("span", {}, `Precisa de ${modNames(missing)}, que não está no perfil.`)
        : null,
      missing.length && !fixed
        ? button(`Instalar ${modNames(missing.slice(0, 1))}`, () => installMod(missing[0], renderInstalled), "", { "data-key": `fix-install:${mod.full_name}` })
        : null,
    );
  };
  const row = (mod) => {
    const toggle = el("input", {
      type: "checkbox",
      class: "switch",
      checked: mod.enabled,
      title: mod.enabled ? "Desligar" : "Ligar",
      "aria-label": `Ativar ${mod.full_name}`,
      "data-key": `toggle:${mod.full_name}`,
      onchange: () => {
        const on = toggle.checked;
        const dependants = on ? 0 : dependantsOf(mod).filter((m) => m.enabled).length;
        if (!dependants) return setEnabled([mod.full_name], on);
        // Fica ligado até a pessoa confirmar.
        toggle.checked = true;
        confirmBox(
          "Desligar mod",
          `${dependWarning(dependants, mod)} Desligar mesmo assim?` + (follow ? " Ele desliga no modpack de todo mundo." : ""),
          "Desligar",
          () => setEnabled([mod.full_name], false),
        );
      },
    });
    const remove = () => {
      const dependants = dependantsOf(mod).length;
      confirmBox(
        "Remover mod",
        (dependants
          ? `${dependWarning(dependants, mod)} Remover mesmo assim?`
          : `Remover ${mod.full_name}?`) + (follow ? " Ele sai do modpack de todo mundo." : ""),
        "Remover",
        async () => {
          await call("uninstall", { game, profile, fullName: mod.full_name });
          renderInstalled();
        },
      );
    };
    const removeButton = fixed ? null : iconAction("modTrash", `Remover ${mod.full_name}`, remove, `remove:${mod.full_name}`);
    removeButton?.classList.add("remove-mod");
    return el(
      "div",
      { class: `item ${mod.enabled ? "" : "off"}` },
      picture(mod.icon),
      el(
        "div",
        { class: "grow" },
        el(
          "div",
          { class: "name" },
          el("span", { class: "mod-name", title:mod.full_name }, (mod.name || mod.full_name).replaceAll("_"," ")),
          mod.name && mod.owner ? el("span",{class:"muted small"}, "por " + mod.owner) : null,
          el("span", { class: "chip" }, mod.version),
          mod.local ? el("span", { class: "chip warn" }, "local") : null,
          mod.held ? el("span", { class: "chip warn", title: "Fica nesta versão até você trocar" }, "versão presa") : null,
        ),
        el("div", { class: "muted small mod-description", title: mod.description }, mod.description),
        problemLine(mod),
      ),
      el("div", { class: "mod-actions" },
        canToggle ? null : el("span", { class: `chip ${mod.enabled ? "on" : ""}` }, mod.enabled ? "Ligado" : "Desligado"),
        !fixed && mod.update
          ? button(`Atualizar para ${mod.update}`, () => installMod(mod.full_name, renderInstalled), "", { "data-key": `update:${mod.full_name}`, "aria-label": `Atualizar ${mod.full_name} para ${mod.update}` })
          : null,
        fixed || mod.local ? null : button("Versão", () => versionDialog(mod), "ghost", { "data-key": `version:${mod.full_name}`, "aria-label": `Versão de ${mod.full_name}` }),
        mod.local ? null : suggestButton(mod.full_name),
        canToggle ? toggle : null,
        removeButton),
    );
  };

  const list = el("div", { class: "list installed" });
  const activeCount=mods.filter(m=>m.enabled).length;
  const status=el("div",{class:"mod-status",role:"group","aria-label":"Filtrar por estado"});
  const choices=[["all","Todos",mods.length],["on","Ativos",activeCount],["off","Inativos",mods.length-activeCount]];
  if(!fixed) choices.push(["update","Atualizações",updates]);
  if(affected.length) choices.push(["broken","Com aviso",affected.length]);
  if(!choices.some(([value])=>value===app.modStatus))app.modStatus="all";
  for(const [value,label,amount] of choices){
    status.append(el("button",{type:"button","data-status":value,"data-key":"mod-status:"+value,
      onclick:()=>{app.modStatus=value;filter()}},label,el("span",{},String(amount))));
  }
  const none = panelEmpty("search", "Nenhum mod encontrado", "Tente outro nome ou altere o filtro.",
    button("Limpar filtros", () => {
      search.value = app.modFilter = "";
      app.modStatus = "all";
      filter();
      search.focus();
    }));
  none.setAttribute("role", "status");
  // Só a lista muda ao digitar: o campo mantém o foco e o cursor.
  const filter = () => {
    for(const btn of status.children) btn.setAttribute("aria-pressed",String(btn.dataset.status===app.modStatus));
    const found = mods.filter(mod => {
      if (app.modStatus==="on" && !mod.enabled) return false;
      if (app.modStatus==="off" && mod.enabled) return false;
      if (app.modStatus==="update" && (!mod.update || mod.held)) return false;
      if (app.modStatus==="broken" && !hasProblem(mod)) return false;
      return matches(app.modFilter, mod.full_name, mod.description);
    });
    count.lastChild.textContent = found.length===mods.length ? mods.length : found.length+" de "+mods.length;
    swap(list, found.map(row));
    none.hidden = found.length > 0;
  };
  const search = el("input", {
    class: "input",
    type: "search",
    placeholder: "Buscar nos meus mods",
    "aria-label": "Buscar nos seus mods",
    value: app.modFilter,
    "data-key": "installed-search",
    oninput: (e) => {
      app.modFilter = e.target.value;
      filter();
    },
  });

  const count = panelCount("Meus mods", mods.length);
  count.lastChild.setAttribute("role","status");
  swap(
    pane,
    paneHead(
      count,
      updates
        ? button(`Atualizar tudo (${updates})`, () =>
            working(async () => {
              const result = await call("update_all", { game, profile });
              if (result) report(result, "Atualização");
              renderInstalled();
            }), "primary")
        : null,
      configs,
      zipAllowed ? localButton : null,
    ),
    banner,
    affected.length
      ? el("div", { class: "notice small mod-warning" },
          el("span", {}, affected.length === 1
            ? "1 mod ligado está sem uma dependência e pode não funcionar."
            : `${affected.length} mods ligados estão sem alguma dependência e podem não funcionar.`),
          button("Mostrar", () => { app.modStatus = "broken"; filter(); }, "ghost", { "data-key": "show-broken" }))
      : null,
    el("div",{class:"installed-tools"},panelSearch(search),status),
    list,
    none,
  );
  filter();
}

/* ---------- configurações dos mods ---------- */

const configName = (path) => path.replace(/^bepinex\/config\//i, "");

function beforeLeavingConfig(go) {
  if(main.querySelector('[data-key="config-save"]:enabled')) {
    confirmBox("Descartar mudanças?", "As alterações neste arquivo ainda não foram salvas.", "Descartar", go);
  } else go();
}

/** Um nível para trás: do arquivo para a lista, da lista para os mods. */
function leaveConfig() {
  const go = () => {
    if (app.configFile) {
      app.configFile = null;
      renderConfig();
    } else {
      app.panel = "installed";
      renderPanel();
    }
  };
  beforeLeavingConfig(go);
}

async function renderConfig() {
  const pane = document.getElementById("pane");
  const [game, profile] = [app.game.id, app.profile];
  const files = await call("config_files", { game, profile });
  const still = () => app.panel === "config" && app.profile === profile && pane?.isConnected;
  if (!still()) return;
  if (!files) return panelError(pane);
  if (app.configFile && files.some((f) => f.path === app.configFile)) return renderConfigFile();
  app.configFile = null;

  const list = el("div", { class: "list config-list" });
  const search = el("input", { class: "input", type: "search", placeholder: "Buscar arquivo", "aria-label": "Buscar arquivo",
    "data-key": "config-search", oninput: () => filter(search.value) });
  const none = panelEmpty("search", "Nenhum arquivo encontrado", "Tente outra parte do nome.",
    button("Limpar busca", () => { search.value = ""; filter(""); search.focus(); }));
  none.setAttribute("role", "status");
  const open = (path) => {
    app.configFile = path;
    renderConfig();
  };
  const filter = (typed) => {
    const shown = files.filter((f) => matches(typed, configName(f.path)));
    none.hidden = !files.length || shown.length > 0;
    swap(list, shown.map((f) => el("div", { class: "item" },
      glyph("modFile"), el("div", { class: "grow name" }, configName(f.path)),
      button("Editar", () => open(f.path), "", { "data-key": `cfg:${f.path}`, "aria-label": `Editar ${configName(f.path)}` }))));
  };
  swap(
    pane,
    paneHead(panelCount("Configurações", files.length), pictogram("prev", "Voltar aos mods", leaveConfig, "", { "data-key": "back-to-mods" })),
    files.length
      ? panelSearch(search)
      : panelEmpty("modTune", "Nenhuma configuração por enquanto", "Os mods criam os arquivos na primeira vez que o jogo abre com eles."),
    list, none,
  );
  filter("");
}

async function renderConfigFile(asText = false) {
  const pane = document.getElementById("pane");
  const [game, profile, path] = [app.game.id, app.profile, app.configFile];
  const [view, info] = await Promise.all([
    call("config_open", { game, profile, path }),
    call("profile_info", { game, profile }),
  ]);
  if (app.panel !== "config" || app.configFile !== path || !pane?.isConnected) return;
  if (!view || !info) {
    app.configFile = null;
    return renderConfig();
  }
  // Num perfil que segue alguém, a sincronização desfaria a mudança, a não ser
  // que o dono do comunitário receba as opções de quem convidou.
  const follow = info.follow;
  const guest = Boolean(follow?.settings && path.toLowerCase().endsWith(".cfg") && view.entries.length);
  const locked = Boolean(follow) && !guest;
  const form = (guest || !asText) && view.entries.length > 0;

  const changed = new Map();
  let editor = null;
  const save = pictogram("save", "Salvar", async () => {
    const result = form
      ? await call("config_save_values", { game, profile, path, before: view.text, changes: [...changed.values()] })
      : await call("config_save_text", { game, profile, path, before: view.text, content: editor.value });
    if (result === undefined) return;
    toast(guest ? `Salvo. Vale para todos depois que o app de ${follow.owner_name} aplicar.` : "Configuração salva.");
    renderConfigFile(asText);
  }, "primary", { "data-key": "config-save", disabled: true });
  const dirty = () => {
    save.disabled = locked || (form ? changed.size === 0 : editor.value === view.text.replaceAll("\r\n", "\n"));
  };

  const control = (entry) => {
    const id = `${entry.section}/${entry.key}`;
    const set = (value) => {
      if (value === entry.value) changed.delete(id);
      else changed.set(id, { section: entry.section, key: entry.key, value });
      dirty();
    };
    const attrs = { "data-key": `opt:${id}`, "aria-label": entry.key, disabled: locked };
    if (entry.kind === "bool") {
      const box = el("input", { type: "checkbox", class: "switch", checked: entry.value.toLowerCase() === "true", ...attrs, onchange: () => set(box.checked ? "true" : "false") });
      return box;
    }
    if (entry.kind === "choice") {
      const options = entry.options.includes(entry.value) ? entry.options : [entry.value, ...entry.options];
      return el("select", { class: "input", ...attrs, onchange: (e) => set(e.target.value) },
        options.map((o) => el("option", { value: o, selected: o === entry.value }, o)));
    }
    return el("input", { class: "input", value: entry.value, inputMode: entry.kind === "number" ? "decimal" : "text", ...attrs, oninput: (e) => set(e.target.value) });
  };
  const option = (entry) => {
    const hints = [
      entry.range ? entry.range.replace(/^From (.+) to (.+)$/, "De $1 a $2") : "",
      entry.default !== null ? `Padrão: ${entry.default || "(vazio)"}` : "",
    ].filter(Boolean).join(" · ");
    return el("div", { class: "option" },
      el("div", { class: "grow" },
        el("b", {}, entry.key),
        entry.description ? el("p", { class: "muted small" }, entry.description) : null,
        hints ? el("p", { class: "muted small" }, hints) : null),
      control(entry));
  };

  let body;
  if (form) {
    let section = null;
    body = el("div", { class: "options" }, view.entries.flatMap((entry) => {
      const head = entry.section === section ? null : el("h2", {}, entry.section);
      section = entry.section;
      return [head, option(entry)].filter(Boolean);
    }));
  } else {
    editor = el("textarea", { class: "input config-text", spellcheck: false, readOnly: locked, value: view.text, "aria-label": configName(path), "data-key": "config-text", oninput: dirty });
    body = editor;
  }

  swap(
    pane,
    paneHead(configName(path),
      pictogram("prev", "Voltar", leaveConfig, "", { "data-key": "config-back" }),
      view.entries.length && !guest
        ? button(asText ? "Ver como opções" : "Editar como texto", () => beforeLeavingConfig(()=>renderConfigFile(!asText)), "ghost", { "data-key": "config-mode" })
        : null,
      save),
    locked ? el("p", { class: "notice" }, follow.community && !follow.settings
      ? `${follow.owner_name} precisa atualizar o AsterLink para os convidados mudarem configurações.`
      : `Este perfil segue ${follow.owner_name}: as configurações são só para ver.`) : null,
    guest ? el("p", { class: "notice" }, `Modpack comunitário: o que você salvar aqui vale para todos depois que o app de ${follow.owner_name} aplicar.`) : null,
    body,
  );
}

/** Todas as palavras digitadas aparecem no nome ou na descrição. */
function matches(typed, ...texts) {
  const where = fold(texts.join(" ")).replaceAll("_", " ");
  return fold(typed).split(/[\s_]+/).every((word) => where.includes(word));
}

/** Para voltar (ou avançar) de versão quando uma atualização quebra o jogo. */
async function versionDialog(mod) {
  const versions = await call("mod_versions", { game: app.game.id, fullName: mod.full_name });
  if (!versions) return;
  if (!versions.length) return toast("Este mod não está mais na Thunderstore.", true);
  let close = () => {};
  const pick = (version, newest) => () => {
    close();
    // A mais nova vai sem número: é o que solta um mod preso.
    installMod(mod.full_name, renderInstalled, newest ? null : version);
  };
  const list = el("div", { class: "choices versions" }, versions.map((version, i) => {
    const current = version === mod.version;
    const note = [i === 0 ? "mais nova" : "", current ? "instalada" : ""].filter(Boolean).join(" · ");
    return button(note ? `${version} · ${note}` : version, pick(version, i === 0), current ? "primary" : "",
      { "data-key": `v:${version}`, disabled: current });
  }));
  close = modal(`Versão de ${mod.full_name}`,
    el("div", { class: "field" },
      el("p", { class: "muted small" }, "Uma versão antiga fica presa: “Atualizar tudo” não mexe nela."),
      list),
    (c) => [button("Fechar", c, "ghost")]);
}

/** Só com alguém para receber. */
const suggestButton = (fullName) =>
  app.net.friends.length && !app.info.network_error
    ? iconAction("send", `Sugerir ${fullName} para um amigo`, () => suggestMod(fullName), `suggest:${fullName}`)
    : null;

function installMod(fullName, then, version = null) {
  return working(async () => {
    const result = await call("install_mod", { game: app.game.id, profile: app.profile, fullName, version });
    if (result) report(result, fullName);
    then();
  });
}

function renderBrowse() {
  const pane = document.getElementById("pane");
  const results = el("div", { class: "browse-results" });
  const total = el("p", { class: "browse-count", role: "status" });
  const restriction = el("p", { class: "notice small", hidden: true }, "Este perfil segue o modpack de um amigo. Só o dono e os convidados podem instalar mods.");
  const picks = el("div", {});
  let ticket = 0;
  let timer;
  let have = new Set();
  let followed = false;
  let shown = "";

  // O que os amigos sugeriram e ainda não está no modpack em uso.
  const drawPicks = async () => {
    const game = app.game.id;
    const listed = app.info.network_error ? [] : (await call("suggestions", { game })) || [];
    const open = listed.filter((s) => !have.has(s.full_name)).slice(0, 6);
    const signature = JSON.stringify([open, followed]);
    if (signature === shown) return;
    const found = await Promise.all(open.map((s) => modInfo(game, s.full_name)));
    if (!picks.isConnected || app.game.id !== game) return;
    shown = signature;
    const pick = ({ full_name: fullName, from }, i) => {
      const cut = fullName.lastIndexOf("-");
      const names = from.length > 2 ? `${from[0]} e mais ${from.length - 1}` : from.join(" e ");
      return el(
        "div",
        { class: "pick" },
        picture(found[i]?.icon),
        el(
          "button",
          { class: "pick-name", type: "button", title: `Ver ${fullName}`, "data-key": `pick-open:${fullName}`, onclick: () => { input.value = app.query.text = fullName; restart(); } },
          el("b", { class: "clip" }, fullName.slice(cut + 1)),
          el("small", { class: "muted clip" }, `Sugerido por ${names}`),
        ),
        button("Instalar", () => installMod(fullName, load), "primary", { "data-key": `pick:${fullName}`, disabled: followed, title: followed ? "Este perfil segue um amigo" : "" }),
      );
    };
    swap(picks, open.length ? [el("h2", { class: "picks-title" }, "Sugeridos por amigos"), el("div", { class: "picks" }, open.map(pick))] : []);
  };
  app.drawPicks = () => picks.isConnected && drawPicks();

  const load = async () => {
    if (!results.isConnected) return;
    const mine = ++ticket;
    const [game, profile] = [app.game.id, app.profile];
    results.setAttribute("aria-busy", "true");
    if (!results.childElementCount) swap(results, spinner());
    const [page, mods, info] = await Promise.all([
      call("search", { game, query: app.query }),
      call("installed", { game, profile }),
      call("profile_info", { game, profile }),
    ]);
    if (mine !== ticket || !results.isConnected) return;
    results.setAttribute("aria-busy", "false");
    if (!page) {
      total.textContent = "";
      swap(results, panelEmpty("info", "Não foi possível buscar mods",
        "Verifique a conexão e tente novamente.", button("Tentar de novo", load, "primary")));
      return;
    }
    have = new Set((mods || []).map((m) => m.full_name));
    followed = Boolean(info?.follow && !info.follow.community);
    restriction.hidden = !followed;
    drawPicks();
    // As categorias vêm da lista do jogo, então só chegam com a resposta.
    swap(category,
      el("option", { value: "" }, "Todas as categorias"),
      page.categories.map((name) => el("option", { value: name, selected: name === app.query.category }, name)));
    category.value = app.query.category;
    total.textContent = page.total === 1 ? "1 mod encontrado" : `${page.total.toLocaleString("pt-BR")} mods encontrados`;
    if (!page.total) {
      const clear = () => {
        category.value = app.query.category = "";
        input.value = app.query.text = "";
        restart();
        input.focus();
      };
      const filtered = app.query.text || app.query.category;
      swap(results, panelEmpty("search", "Nenhum mod encontrado",
        filtered ? "Tente outro nome ou mude a categoria." : "A lista deste jogo está vazia.",
        filtered ? button("Limpar filtros", clear) : button("Atualizar lista", () => refresh.click())));
      return;
    }
    const pages = Math.max(1, Math.ceil(page.total / page.page_size));
    const turn = (delta) => () => {
      if (results.getAttribute("aria-busy") === "true") return;
      app.query.page += delta;
      pane.scrollTop = 0;
      if (matchMedia("(max-width: 760px)").matches) pane.scrollIntoView({ block: "start" });
      load();
    };
    const card = (mod) =>
      el(
        "article",
        { class: "mod", "aria-label": mod.name },
        el(
          "div",
          { class: "row" },
          picture(mod.icon),
          el(
            "div",
            { class: "grow" },
            el("div", { class: "clip", title: mod.full_name }, el("b", {}, mod.name)),
            el("div", { class: "muted small clip" }, `${mod.owner} · ${mod.version}`),
          ),
        ),
        el("div", { class: "desc", title: mod.description }, mod.description),
        el("div", { class: "mod-stats" },
          el("span", { title: "Downloads" }, glyph("modDownload"), number(mod.downloads), el("span", { class: "sr" }, " downloads")),
          el("span", { title: "Curtidas" }, glyph("heart"), number(mod.rating), el("span", { class: "sr" }, " curtidas"))),
        el("div", { class: "mod-controls" },
          iconAction("modLink", `Abrir página de ${mod.name}`, () => call("open_url", { url: mod.url }), `page:${mod.full_name}`),
          suggestButton(mod.full_name),
          have.has(mod.full_name)
            ? el("span", { class: "installed-label" }, glyph("accept"), "Instalado")
            : button("Instalar", () => installMod(mod.full_name, load), "primary", { "data-key": `install:${mod.full_name}`, "aria-label": `Instalar ${mod.name}`, disabled: followed, title: followed ? "Este perfil segue um amigo" : "" }),
        ),
      );
    swap(
      results,
      el("div", { class: "mods" }, page.items.map(card)),
      pages > 1 && el(
        "div",
        { class: "row browse-pages", role: "group", "aria-label": "Páginas dos resultados" },
        button("Anterior", turn(-1), "", { disabled: app.query.page === 0 }),
        el("span", { class: "muted" }, `${app.query.page + 1} / ${pages}`),
        button("Próxima", turn(1), "", { disabled: app.query.page + 1 >= pages }),
      ),
    );
  };

  const restart = () => {
    clearTimeout(timer);
    if (!results.isConnected) return;
    app.query.page = 0;
    load();
  };
  const input = el("input", {
    type: "search",
    class: "input",
    placeholder: "Buscar na Thunderstore",
    "aria-label": "Buscar mods",
    value: app.query.text,
    "data-key": "mod-search",
    oninput: (e) => {
      app.query.text = e.target.value;
      clearTimeout(timer);
      timer = setTimeout(restart, 250);
    },
  });
  const sort = el(
    "select",
    { class: "input", "aria-label": "Ordenar", "data-key": "sort", onchange: (e) => { app.query.sort = e.target.value; restart(); } },
    [["downloads", "Mais baixados"], ["rating", "Mais curtidos"], ["updated", "Atualizados há pouco"], ["name", "Nome"]]
      .map(([value, label]) => el("option", { value, selected: value === app.query.sort }, label)),
  );
  const category = el(
    "select",
    { class: "input", "aria-label": "Categoria", "data-key": "category", onchange: (e) => { app.query.category = e.target.value; restart(); } },
    el("option", { value: "" }, "Todas as categorias"),
  );
  const refresh = pictogram("modRefresh", "Atualizar lista", async () => {
    swap(results, spinner());
    await call("refresh_mods", { game: app.game.id });
    load();
  });
  swap(pane, paneHead("Buscar mods", refresh),
    el("div", { class: "browse-bar" }, panelSearch(input), category, sort),
    restriction, picks, total, results);
  load();
}

/* ---------- amigos ---------- */

/* Seguir o modpack de um amigo */

function summary(report) {
  const parts = [
    [report.added.length, "novo(s)"],
    [report.changed.length, "atualizado(s)"],
    [report.removed.length, "removido(s)"],
    [report.configs, "configuração(ões)"],
  ].filter(([count]) => count).map(([count, label]) => `${count} ${label}`);
  return parts.join(", ") || "nada mudou";
}

function tellSync(profile, result) {
  if (!result) return toast(`"${profile}" já está igual ao do amigo.`);
  toast(`"${profile}": ${summary(result)}.`);
  if (result.from_friend) toast(`${result.from_friend} arquivo(s) vieram do PC do amigo.`);
  if (result.pending.length) toast(`Ainda faltam, porque só o amigo tem: ${result.pending.join(", ")}. Chegam quando o app dele estiver aberto.`, true);
  if (result.skipped.length) toast(`Ficaram de fora (fora da Thunderstore): ${result.skipped.join(", ")}`, true);
}

/** Antes de jogar: se o amigo estiver online, puxa o que mudou. */
async function freshen(game, profile) {
  const info = await call("profile_info", { game, profile });
  if (!info?.follow) return;
  await working(async () => {
    try {
      const result = await invoke("sync_profile", { game, profile, force: false });
      if (result) tellSync(profile, result);
    } catch (error) {
      toast(`Abrindo com a versão que você já tem. ${error}`, true);
    }
  });
}

function followBanner(game, profile, follow) {
  const sync = () =>
    working(async () => {
      const result = await call("sync_profile", { game, profile, force: true });
      if (result !== undefined) tellSync(profile, result);
      renderPanel();
    });
  const stop = () =>
    confirmBox("Parar de seguir", "O perfil fica como está e não muda mais sozinho.", "Parar de seguir", async () => {
      await call("stop_following", { game, profile });
      renderPanel();
    });
  const auto = el("input", {
    type: "checkbox",
    class: "switch",
    checked: follow.auto,
    "data-key": "auto-sync",
    onchange: async () => {
      await call("set_auto_sync", { game, profile, auto: auto.checked });
      renderPanel();
    },
  });
  const copy = () =>
    working(async () => {
      const created = await call("copy_profile", { game, profile });
      if (!created) return;
      chooseProfile(created);
      toast(`Criado o perfil "${created}". Ele é seu e não muda junto com o do amigo.`);
      renderGame();
    });
  const how = follow.community
    ? `Modpack comunitário: você pode ${follow.toggles ? "pôr, tirar, ligar e desligar" : "pôr e tirar"} mods${follow.files ? ", inclusive .zip," : ""}${follow.settings ? " e mudar as configurações deles" : ""}. O que mudar vale para todos depois que o app de ${follow.owner_name} aplicar.`
    : follow.auto
      ? "Atualiza sozinho quando o modpack muda, mesmo com o amigo offline."
      : "Atualização automática desligada: só muda quando você clicar em Sincronizar agora.";
  const waiting = follow.pending === 1 ? "1 mudança sua está" : `${follow.pending} mudanças suas estão`;
  return el(
    "div",
    { class: "card" },
    el(
      "div",
      { class: "row spread" },
      el("div", {}, el("b", {}, `Modpack "${follow.profile}" de ${follow.owner_name}`), el("div", { class: "muted small" }, how)),
      el("span", { class: `chip ${follow.online ? "on" : ""}` }, follow.online ? "Amigo online" : "Amigo offline"),
    ),
    follow.error ? el("p", { class: "notice error" }, follow.error) : null,
    follow.pending ? el("p", { class: "notice" }, `${waiting} esperando ${follow.owner_name} abrir o app, com o jogo fechado.${follow.files ? " Para um .zip, deixe o seu aberto também." : ""}`) : null,
    follow.skipped.length ? el("p", { class: "notice" }, `Fora do seu perfil, por não virem da Thunderstore: ${follow.skipped.join(", ")}`) : null,
    el("label", { class: "row", style: "margin-top:.9rem" }, auto, "Sincronizar automaticamente"),
    el("div", { class: "row", style: "margin-top:.8rem" }, button("Sincronizar agora", sync, "primary"), button("Copiar para um perfil meu", copy, "", { "data-key": "copy-profile" }), button("Parar de seguir", stop, "ghost")),
  );
}

async function followPack(friend, pack) {
  const game = app.games.find((g) => g.id === pack.game_id);
  if (!game?.supported) return toast("Esse jogo não é suportado aqui.", true);
  const trust = el("input", { type: "checkbox", class: "switch", "data-key": "trust" });
  modal(
    "Seguir modpack",
    el(
      "div",
      { class: "field" },
      el("p", {}, `"${pack.profile}" de ${friend.name} · ${game.name} · ${pack.mods} mod(s)`),
      el("p", { class: "muted small" }, "Cria um perfil seu que acompanha o dele: mods, versões e configurações. Os seus outros perfis não mudam."),
      modsToFollow(friend, pack),
      el(
        "label",
        { class: "notice row" },
        trust,
        el("span", { class: "grow" }, `Confio nos arquivos de ${friend.name}: aceitar mods de fora da Thunderstore, que vêm do PC dessa pessoa com o app aberto. São programas que vão rodar no seu PC.`),
      ),
    ),
    (close) => [
      button("Cancelar", close, "ghost"),
      button("Seguir", () => {
        const trusted = trust.checked;
        close();
        working(async () => {
          const profile = await call("follow_pack", { friend: friend.id, slot: pack.slot, trust: trusted });
          if (profile === undefined) return;
          toast("Baixando o modpack...");
          const result = await call("sync_profile", { game: game.id, profile, force: true });
          if (result) tellSync(profile, result);
          app.back=app.view==="friends"?"friends":app.view==="packs"?"packs":app.back;
          app.game = game;
          app.panel = "installed";
          chooseProfile(profile);
          show("game");
        });
      }, "primary"),
    ],
  );
  modalRoot.querySelector(".actions button")?.focus();
}

/** A lista do que vai entrar, para a pessoa decidir antes. */
function modsToFollow(friend, pack) {
  const summary = el("p", { class: "small" }, "Lendo a lista de mods...");
  const list = el("div", { class: "modlist", hidden: true });
  invoke("friend_mods", { friend: friend.id, slot: pack.slot }).then(
    (mods) => {
      const outside = mods.filter((m) => m.local).length;
      summary.textContent = outside
        ? `Vão entrar ${mods.length} mod(s), ${outside} de fora da Thunderstore.`
        : `Vão entrar ${mods.length} mod(s), todos da Thunderstore.`;
      list.hidden = !mods.length;
      // Os de fora primeiro: são os que pedem confiança.
      list.replaceChildren(
        ...[...mods].sort((a, b) => Number(b.local) - Number(a.local) || a.full_name.localeCompare(b.full_name)).map((m) =>
          el(
            "div",
            { class: "modline" },
            el("span", { class: "grow clip" }, m.full_name),
            m.enabled ? null : el("span", { class: "chip" }, "desligado"),
            m.local ? el("span", { class: "chip warn" }, "de fora") : null,
            el("span", { class: "muted" }, m.version),
          ),
        ),
      );
    },
    (error) => (summary.textContent = `Não deu para ver a lista: ${error}`),
  );
  return el("div", { class: "mods-preview" }, summary, list);
}

/** Por que não há modpack para mostrar. `all`: tudo que o amigo compartilha. */
function whyNoPacks(friend, all, game) {
  const theirs = friend.card?.app;
  const names = [...new Set(all.map((p) => app.games.find((g) => g.id === p.game_id)?.name || p.game_id))];
  const reason = all.length
    ? `${friend.name} compartilha modpack de ${names.join(", ")}, e não de ${game.name}.`
    : friend.slots
      ? `${friend.name} compartilha um modpack que este app não conseguiu abrir. Atualizem o ASTERLINK nos dois PCs.`
      : `${friend.name} não ligou "Compartilhar com amigos" em nenhum perfil. A chave fica na página do jogo, em Gerenciar perfis.`;
  const extra =
    theirs && theirs !== app.info.version
      ? `Vocês estão em versões diferentes: ${friend.name} na ${theirs}, você na ${app.info.version}.`
      : friend.online
        ? ""
        : `${friend.name} está offline agora.`;
  return el("div", { class: "why" }, el("p", { class: "muted" }, reason), extra ? el("p", { class: "muted small" }, extra) : null);
}

function packList(friend, all, game) {
  const packs = game ? all.filter((p) => p.game_id === game.id) : all;
  if (!packs.length) return whyNoPacks(friend, all, game);
  return el(
    "div",
    { class: "list" },
    packs.map((pack) => {
      const game = app.games.find((g) => g.id === pack.game_id);
      return el(
        "div",
        { class: "item" },
        el("div", { class: "grow" }, el("div", { class: "name" }, pack.profile), el("div", { class: "muted small" }, `${game?.name || pack.game_id} · ${pack.mods} mod(s)${pack.community ? " · você pode pôr e tirar mods" : ""}`)),
        button("Seguir", () => followPack(friend, pack), "primary", { "data-key": `follow:${friend.id}:${pack.slot}` }),
      );
    }),
  );
}

/** Na página do jogo: o que os amigos compartilham dele. */
async function packsDialog() {
  const game = app.game;
  const body = el("div", { class: "field" }, spinner());
  modal(`Modpacks dos amigos · ${game.name}`, body, (close) => [button("Fechar", close, "ghost")]);
  const trouble = serverTrouble();
  if (trouble || !app.net.friends.length) {
    body.replaceChildren(el("p", {}, trouble || "Nenhum amigo ainda. Adicione pessoas na aba Amigos."));
    return;
  }
  const blocks = await Promise.all(
    app.net.friends.map(async (friend) => {
      try {
        const packs = await invoke("friend_packs", { friend: friend.id });
        return [el("h2", {}, friend.name), packList(friend, packs, game)];
      } catch (error) {
        return [el("h2", {}, friend.name), el("p", { class: "notice error" }, String(error))];
      }
    }),
  );
  if (body.isConnected) body.replaceChildren(...blocks.flat());
}

/** Na aba Amigos: tudo que um amigo compartilha. */
async function friendPacks(friend) {
  const packs = await call("friend_packs", { friend: friend.id });
  if (!packs) return;
  modal(`Modpacks de ${friend.name}`, packList(friend, packs), (close) => [button("Fechar", close, "ghost")]);
}

async function testLink(friend) {
  toast(`Testando a conexão com ${friend.name}...`);
  const result = await call("probe", { friend: friend.id });
  if (result) {
    const path = result.via === "direct" ? "direto, de um PC ao outro" : "só pelo servidor";
    toast(`${friend.name} (${path}): conexão em ${result.connect_ms} ms, ${result.megabytes_per_second.toLocaleString("pt-BR", { maximumFractionDigits: 1 })} MB/s.`);
  }
}

/** Por que não dá para falar com os amigos agora; vazio se está tudo bem. */
function serverTrouble() {
  const { state, message } = app.net.status;
  return (
    {
      unset: "Falta o endereço do servidor. Coloque nos Ajustes.",
      connecting: "Conectando ao servidor...",
      replaced: "Este perfil de amigos foi aberto em outro PC. Aqui ele ficou parado.",
      failed: message && `${message[0].toUpperCase()}${message.slice(1)}. Tentando de novo sozinho.`,
    }[state] || ""
  );
}

function pictogram(key,text,onclick,kind='',attrs={}){
  const btn=button(text,onclick,kind,attrs);
  btn.prepend(glyph(key));
  return btn;
}
function iconAction(key,label,onclick,id){
  return el('button',{type:'button',class:'solo','data-key':id,'aria-label':label,title:label,onclick},glyph(key));
}
// Sem foto, aparece a primeira letra do nome.
const CARD_COLORS=['#ffb8c9','#9fdcff','#b9a7ff','#8ee6cf','#ffd58a','#ffab91'];
const COLOR_NAMES=['Automática','Rosa','Azul','Violeta','Menta','Dourado','Coral'];
function cardColor(person){
  const chosen=person.card?.color;
  if(chosen)return CARD_COLORS[chosen-1];
  // O nome é o mesmo nos dois PCs, então a cor automática também.
  const hash=[...String(person.name||'')].reduce((sum,c)=>sum+c.codePointAt(0),0);
  return CARD_COLORS[hash%CARD_COLORS.length];
}
function portrait(person){
  const photo=person.card?.photo;
  const box=el('span',{class:'portrait'},photo
    ?el('img',{src:'data:image/jpeg;base64,'+photo,alt:''})
    :el('span',{class:'initial','aria-hidden':'true'},([...String(person.name||'').trim()][0]||'?').toUpperCase()));
  box.style.setProperty('--card',cardColor(person));
  if(person.card?.frame)box.dataset.frame=person.card.frame;
  return box;
}

async function copyText(input){
  let done=false;
  try{await navigator.clipboard.writeText(input.value);done=true}catch{
    input.select();try{done=document.execCommand('copy')}catch{}
  }
  toast(done?'Código copiado.':'Selecione o código e use Ctrl+C.',!done);
  return done;
}
function ticket(){
  const mine=el('input',{class:'ticket-code','aria-label':'Meu código de amigo',value:app.myCode||'',readOnly:true,'data-key':'my-code',onfocus:e=>e.target.select()});
  const copy=iconAction('copy','Copiar código',async()=>{
    if(!mine.value)return;
    if(await copyText(mine)){
      copy.replaceChildren(glyph('accept'),'Copiado');
      setTimeout(()=>copy.replaceChildren(glyph('copy'),'Copiar'),1700);
    }
  },'copy-code');
  copy.disabled=!app.myCode;
  copy.append('Copiar');
  copy.classList.add("copy-ticket");
  const me={name:app.info.player_name||'Você',card:app.card};
  const id=el('div',{class:'ticket'},
    el('div',{class:'ticket-top'},el('span',{class:'ticket-brand'},'ASTERLINK'),
      el('div',{class:'ticket-me'},portrait(me),el('div',{class:'ticket-who'},el('strong',{class:'clip'},me.name),
        app.card.phrase?el('span',{class:'clip'},app.card.phrase):null))),
    el('div',{class:'ticket-stub'},el('div',{class:'grow'},el('label',{},'Código de amigo',mine)),copy)
  );
  if(app.card.color)id.style.background=CARD_COLORS[app.card.color-1];
  const statusIcon=glyph(app.info.visible?'eye':'offline');
  const visible=el('input',{type:'checkbox',class:'switch',checked:app.info.visible,'data-key':'visible',
    onchange:async()=>{
      visible.disabled=true;
      try{
        await saveSettings({visible:visible.checked});
        visible.checked=app.info.visible;
        const stamp=document.querySelector('.presence-label .glyph');
        if(stamp)stamp.replaceWith(glyph(visible.checked?'eye':'offline'));
        netLabel();
      }finally{visible.disabled=false}
    }});
  return el('aside',{class:'identity'},id,
    el('section',{id:'playing'}),
    el('div',{class:'presence'},
      el('label',{class:'presence-label'},statusIcon,'Aparecer online',visible),
      el('p',{class:'muted'},'No modo invisível, o envio de arquivos aos amigos fica pausado.')));
}
function addFriend(){
  const theirs=el('input',{class:'input','aria-label':'Código de amigo',placeholder:'Ex. 7KQ2-9XMA-4TRD',maxLength:32,'data-key':'their-code',autocomplete:'off',spellcheck:false});
  const ask=el('div',{class:'pack-fields'},
    el('label',{class:'field'},'Código do seu amigo',theirs),
    el('p',{class:'muted small'},'Peça o código que aparece no cartão da aba Amigos.'),
    window.PREVIA?pictogram("user","Usar código de exemplo",()=>{theirs.value="245-783-091";theirs.dispatchEvent(new Event("input"));theirs.focus()}):null);
  let send;
  const add=async()=>{
    const code=theirs.value.trim();
    if(!code||send.disabled)return;
    send.disabled=true;
    const friend=await call('add_code',{code});
    send.disabled=false;
    if(!friend)return;
    await refreshNetwork();
    if(theirs.isConnected)modal('Pedido enviado',el('p',{},'Confirme com a outra pessoa se o número ',el('strong',{},friend.code),' aparece nos dois PCs.'),close=>[button('Ver pedidos',()=>{close();app.friendTab="requests";show("friends")},"primary")]);
  };
  modal('Adicionar amigo',ask,close=>[button('Cancelar',close,'ghost'),send=pictogram('send','Enviar pedido',add,'primary',{disabled:true})]);
  theirs.addEventListener('input',()=>send.disabled=!theirs.value.trim());
  theirs.addEventListener('keydown',e=>{if(e.key==='Enter'){e.preventDefault();add()}});
}
function peopleHeading(label,number){
  return el('h2',{class:'group-title'},label,number?el('span',{},number):null);
}
const gameName=id=>app.games.find(g=>g.id===id)?.name||id;

/** Quem está com um jogo aberto com mods, e em qual modpack. */
function playingSection(box){
  const playing=app.net.friends.filter(f=>f.online&&f.playing);
  const rows=playing.map(f=>{
    const {game_id,profile,mods}=f.playing;
    const game=app.games.find(g=>g.id===game_id);
    return el('article',{class:'activity'},
      game?packCover(game):el('div',{class:'cover pack-cover'}),
      el('div',{class:'activity-copy'},
        el('strong',{class:'clip'},f.name),
        el('span',{class:'clip'},gameName(game_id)),
        el('small',{class:'clip'},`${profile} · ${mods} ${mods===1?'mod':'mods'}`)),
      pictogram('packs','Modpacks',()=>friendPacks(f),'open-pack',{'data-key':'now:'+f.id}));
  });
  box.hidden=!rows.length;
  swap(box,peopleHeading('Jogando agora',String(rows.length)),rows);
}

function friendsLive(){
  const boxes=['server','requests','friends','outgoing'].map(id=>document.getElementById(id));
  if(boxes.some(box=>!box))return;
  const [server,requests,friends,outgoing]=boxes;
  const now=document.getElementById('playing');
  if(now) playingSection(now);
  const {state}=app.net.status;
  const trouble=serverTrouble();
  swap(server,
    trouble?el('p',{class:'notice '+(state==='connecting'?'':'error')},trouble):null,
    state==='unset'?button('Abrir ajustes',()=>{settingsTab='connection';show('settings')},'primary'):null,
    state==='replaced'?button('Usar neste PC',()=>call('reconnect'),'primary'):null);
  const remove=(f,inFlight=false)=>()=>{
    const text=inFlight?'O pedido para '+f.name+' será cancelado.':f.name+' deixará de ver seus modpacks.';
    const label=inFlight?'Cancelar pedido':'Remover amigo';
    modal(label,el('p',{},text),close=>[button('Voltar',close,'ghost'),button(label,async()=>{
      close();await call('unfriend',{id:f.id});await refreshNetwork();
    },'danger')]);
  };
  const options=f=>()=>{
    const actions=el('div',{class:'person-actions'},
      pictogram("send","Conversar",()=>openChat(f),"primary"),
      pictogram("packs","Modpacks",()=>friendPacks(f)),
      f.online?pictogram('ping','Testar conexão',()=>{closeModal();testLink(f)},'',{'data-key':'test:'+f.id}):null,
      pictogram('remove','Remover amigo',remove(f),'danger',{'data-key':'del:'+f.id}));
    modal("Perfil de "+f.name,[profileCard(f),actions],close=>[button('Fechar',close,'ghost')]);
  };
  const answer=(r,accept)=>async()=>{
    await call('answer_request',{id:r.id,accept});await refreshNetwork();
    if(!app.net.requests.some(p=>p.id===r.id))toast(accept?r.name+' agora está na sua lista.':'Pedido recusado.');
  };
  const bio=(f,...desc)=>el('div',{class:'person-copy'},el('div',{class:'person-name'},el('strong',{class:'clip'},f.name),el('span',{class:'friend-tag'},'#'+f.code)),desc);
  const about=({card})=>{
    const parts=[card.phrase,card.game?'Favorito: '+card.game:''].filter(Boolean);
    return parts.length?el('p',{class:'person-about'},parts.join(' · ')):null;
  };
  const requestRows=app.net.requests.map(r=>el('article',{class:'person request'},
    portrait(r),bio(r,el('p',{},'Confira se o número é o mesmo nos dois PCs.')),
    el('div',{class:'people-tools'},
      button('Recusar',answer(r,false),'ghost',{'data-key':'no:'+r.id}),
      pictogram('accept','Aceitar',answer(r,true),'confirm',{'data-key':'yes:'+r.id}))));
  const incomingFocused=requests.contains(document.activeElement);
  swap(requests,requestRows.length?peopleHeading('Pedidos recebidos',String(requestRows.length)):null,requestRows);
  const rows=[...app.net.friends].sort((a,b)=>Number(!!b.unread)-Number(!!a.unread)||Number(b.online)-Number(a.online)||a.name.localeCompare(b.name,'pt-BR')).map(f=>el('article',{class:'person','data-cover':String(f.card.cover||0)},
    el("button",{class:"person-profile",type:"button","data-key":"friend:"+f.id,"aria-label":"Ver perfil de "+f.name,title:"Ver perfil de "+f.name,onclick:options(f)},
    portrait(f),bio(f,el('p',{class:'presence-state '+(f.online?'here':'away')},f.online?(f.playing?'Jogando '+gameName(f.playing.game_id):'Online'):'Offline'),
    f.unread&&f.last?el("p",{class:"last-line clip"},previewText(f.last)):about(f))),
    el('div',{class:'people-tools'},
    pictogram('send',f.unread?`Conversar (${f.unread})`:'Conversar',()=>openChat(f),f.unread?'primary':'',{'data-key':'chat:'+f.id}),
    pictogram('packs','Modpacks',()=>friendPacks(f),'open-pack',{'data-key':'packs:'+f.id}),
    iconAction('more','Opções de '+f.name,options(f),'extra:'+f.id))));
  const hadFriendFocus=friends.contains(document.activeElement);
  const tools=document.getElementById("friend-tools");
  tools.querySelector('[data-tab=all] b').textContent=rows.length;
  tools.querySelector('[data-tab=online] b').textContent=app.net.friends.filter(f=>f.online).length;
  tools.querySelector('[data-tab=requests] b').textContent=app.net.requests.length+app.net.outgoing.length;
  tools.querySelector('[data-tab=requests]').classList.toggle("pending",!!requestRows.length);
  swap(friends,rows);
  const sent=app.net.outgoing.map(f=>el('article',{class:'person'},portrait(f),
    bio(f,el('p',{class:'waiting'},glyph('clock'),'Aguardando resposta')),
    button('Cancelar pedido',remove(f,true),'ghost withdraw',{'data-key':'del:'+f.id})));
  const hadSentFocus=outgoing.contains(document.activeElement);
  swap(outgoing,sent.length?peopleHeading('Pedidos enviados',String(sent.length)):null,sent);
  filterFriends();
  if((hadFriendFocus&&!rows.length)||(hadSentFocus&&!sent.length)||(incomingFocused&&!requestRows.length))main.querySelector('.invite')?.focus({preventScroll:true});
}
async function saveSettings(changes){
  const next={...app.info,...changes};
  try{
    await invoke('save_settings',{playerName:next.player_name,visible:next.visible,serverUrl:next.server_url});
    app.info=await invoke('get_state');
    return true;
  }catch(error){toast(error,true);return false}
}
function filterFriends(){
  const tools=document.getElementById("friend-tools");
  const tab=app.friendTab||"all";
  const pending=tab==="requests";
  const text=tools.querySelector("input").value;
  for(const btn of tools.querySelectorAll("[data-tab]"))btn.setAttribute("aria-pressed",String(btn.dataset.tab===tab));
  document.getElementById("requests").hidden=!pending;
  document.getElementById("outgoing").hidden=!pending;
  document.getElementById("friends").hidden=pending;
  const people=[...main.querySelectorAll(pending?"#requests .person, #outgoing .person":"#friends .person")];
  for(const row of people) {
    row.hidden=(tab==="online"&&!row.querySelector(".here"))||!matches(text,row.querySelector(".person-name").textContent);
  }
  for(const group of main.querySelectorAll("#requests,#outgoing")){
    group.hidden=!pending||!group.querySelector(".person:not([hidden])");
  }
  const none=document.getElementById("no-friends");
  none.hidden=people.some(row=>!row.hidden);
  if(!none.hidden){
    const label=text?"Nenhum resultado":pending?"Nenhum pedido pendente":tab==="online"?"Nenhum amigo online":"Adicione seu primeiro amigo";
    const reset=button("Ver todos",()=>{tools.querySelector("input").value="";app.friendTab="all";filterFriends()});
    const add=pictogram("add","Adicionar amigo",addFriend,"primary");
    none.replaceChildren(panelEmpty(pending?"inbox":"friends",label,text?"Tente outro nome ou código.":
      pending?"Os pedidos enviados e recebidos vão aparecer aqui.":tab==="online"?"Você ainda pode enviar mensagens para quem está offline.":
      "Compartilhe seu código ou peça o código de um amigo.",text||tab==="online"?reset:add));
  }
}
async function renderFriends(){
  backdrop(null);
  if(app.info.network_error){
    swap(main,el('div',{class:'space-page'},el('h1',{},'Amigos'),el('p',{class:'notice error'},app.info.network_error)));
    return;
  }
  app.myCode||=await call('my_code')||'';
  app.card=await call('my_card')||app.card;
  if(app.view!=='friends')return;
  const search=el("input",{class:"input",type:"search",placeholder:"Buscar por nome ou código","aria-label":"Buscar por nome ou código",
    "data-key":"friend-search","aria-keyshortcuts":"Control+k",oninput:filterFriends});
  const tabs=el("div",{class:"segments",role:"group","aria-label":"Exibir amigos"});
  for(const [value,label] of [["all","Todos"],["online","Online"],["requests","Pedidos"]]){
    tabs.append(el("button",{type:"button",class:value==="online"?"online-filter":"","data-tab":value,
      "data-key":"friend-tab:"+value,onclick:()=>{app.friendTab=value;filterFriends()}},label,el("b",{})));
  }
  const tools=el("div",{id:"friend-tools"},tabs,panelSearch(search));
  const list=el('div',{class:'roster'},el('div',{id:'server'}),tools,el("div",{id:"no-friends",hidden:true,role:"status"}),
    el('section',{id:'requests'}),el('section',{id:'friends'}),el('section',{id:'outgoing'}));
  swap(main,el('div',{class:'space-page social'},
    pageTitle("Amigos",pictogram("add","Adicionar amigo",addFriend,"primary invite")),
    el('div',{class:'friends-layout'},list,ticket())));
  friendsLive();
}


/* ---------- perfil ---------- */

const COVER_NAMES=['Sem capa','Órbita','Cometa','Saturno','Céu'];
const FRAME_NAMES=['Anel','Anel duplo','Brilho','Pontilhada'];

/** O cartão de uma pessoa, como os amigos veem. */
function profileCard(person){
  const card=person.card||{};
  const box=el('div',{class:'me-card','data-cover':String(card.cover||0)},
    portrait(person),
    el('div',{class:'me-who'},
      el('strong',{class:'clip'},person.name||'Sem nome'),
      card.phrase?el('p',{},card.phrase):null,
      card.game?el('small',{},glyph("heart"),card.game):null));
  box.style.setProperty('--card',cardColor(person));
  return box;
}

// Rascunho da sessão. Nada é enviado aos amigos antes de salvar.
let profileDraft=null;
async function renderMe(){
  backdrop(null);
  if(app.info.network_error){
    swap(main,el('div',{class:'space-page'},el('h1',{},'Perfil'),el('p',{class:'notice error'},app.info.network_error)));
    return;
  }
  app.card=await call('my_card')||app.card;
  if(app.card.photo&&!Atelier.match(app.card.photo)){
    try{
      const key=localStorage.getItem('aster:avatar');
      if(/^[0-5]:[0-5]$/.test(key))await Atelier.avatar(...key.split(':').map(Number));
    }catch{}
  }
  if(app.view!=='me')return;
  const formName=el('input',{class:'input',id:'friend-name',value:profileDraft?.name??app.info.player_name,maxLength:40,'data-key':'name'});
  // O que está na tela, ainda sem salvar.
  const draft={...(profileDraft?.card||app.card)};
  let storedFX=Atelier.effect(),fx=profileDraft?.fx??storedFX;
  const lights=Atelier.lightfield();
  const cardChanged=()=>['color','phrase','game','photo','cover','frame'].some(key=>(draft[key]||0)!==(app.card[key]||0));
  const preview=el('div',{class:'me-preview',"aria-label":"Prévia do perfil"});
  const counter=el("small",{class:"counter"});
  const note=el("span",{class:"draft-state",role:"status"});
  const undo=button("Desfazer",()=>{profileDraft=null;renderMe()},"ghost",{"data-key":"reset-profile"});
  const unsaved=()=>formName.value.trim()!==app.info.player_name||cardChanged()||fx!==storedFX;
  const save=pictogram('save','Salvar perfil',async()=>{
    const page=preview.closest(".me");
    page.inert=true;
    note.textContent="Salvando…";
    try{
      const name=formName.value.trim();
      let ok=name===app.info.player_name || await saveSettings({player_name:name});
      if(ok&&cardChanged()){
        const saved=await call('save_card',{card:draft});
        if(saved){app.card=saved;Object.assign(draft,saved)}
        ok=Boolean(saved);
      }
      if(ok&&fx!==storedFX){
        if(Atelier.saveEffect(fx))storedFX=fx;
        else{toast('Não foi possível salvar o efeito neste aparelho.',true);return}
      }
      if(ok){
        try{localStorage.setItem('aster:avatar',Atelier.match(draft.photo)||'')}catch{}
        profileDraft=null;formName.value=name;station.play('saved');
        toast('Perfil salvo.');await refreshNetwork();
        if(motionAllowed())preview.animate([{filter:'brightness(1.24)'},{filter:'none'}],{duration:520});
      }
    }finally{
      page.inert=false;
      if(page.isConnected)changed();
    }
  },'primary profile-save',{disabled:true});
  const changed=()=>{
    const dirty=unsaved();
    profileDraft=dirty?{name:formName.value,card:{...draft},fx}:null;
    save.disabled=!formName.value.trim()||!dirty;
    undo.hidden=!dirty;
    formName.setAttribute("aria-invalid",String(!formName.value.trim()));
    note.textContent=!formName.value.trim()?"Digite seu nome":dirty?"Alterações não salvas":"";
    counter.textContent=phrase.value.length+" / 60";
    const person={name:formName.value.trim(),card:draft};
    const card=profileCard(person),old=preview.firstChild;
    const id=[draft.frame,draft.color,draft.cover,draft.photo,person.name[0]].join('|');
    if(old&&preview.identity===id)old.lastChild.replaceWith(card.lastChild);
    else{
      card.insertBefore(el('span',{class:'profile-art','aria-hidden':'true'}),card.lastChild);
      preview.replaceChildren(card);
      if(old&&motionAllowed())card.firstChild.animate([{scale:.93},{scale:1}],{duration:290,easing:'cubic-bezier(.2,.85,.2,1.45)'});
      preview.identity=id;
      frames.querySelectorAll(".portrait").forEach((p,i)=>p.replaceWith(portrait({name:person.name,card:{...draft,frame:i}})));
    }
    lights.dataset.fx=fx;
    lights.style.setProperty('--tint',cardColor(person));
    const current=Atelier.match(draft.photo)?.split(':').map(Number);
    avatars.querySelectorAll('.avatar-pick').forEach((pick,i)=>{
      const selected=current?.[0]===i;
      pick.setAttribute('aria-pressed',String(selected));
      const src=Atelier.source(i,selected?current[1]:i);
      if(pick.firstChild.src!==src)pick.firstChild.src=src;
    });
    removePhoto.disabled=!draft.photo;
    for(const [key,row] of Object.entries({color:colors,cover:covers,frame:frames,fx:effects})){
      row.querySelectorAll('button').forEach((b,i)=>b.setAttribute('aria-pressed',String(key==='fx'?Object.keys(Atelier.fxNames)[i]===fx:i===(draft[key]||0))));
    }
    colors.querySelector(".choice-value").textContent=COLOR_NAMES[draft.color||0];
  };
  formName.addEventListener('input',changed);
  const file=el('input',{type:'file',accept:'image/*',hidden:true,id:'photo-file'});
  const removePhoto=button('Remover foto',()=>{draft.photo='';removePhoto.disabled=true;changed()},'ghost',{disabled:!draft.photo,'data-key':'no-photo'});
  file.addEventListener('change',async()=>{
    const chosen=file.files[0];
    file.value='';
    if(!chosen)return;
    try{await Atelier.crop(chosen,photo=>{draft.photo=photo;changed()})}catch{toast('Não deu para abrir essa imagem.',true)}
  });
  /** Uma fileira de escolhas em que só uma fica marcada. */
  const choices=(key,names,draw,group,label)=>{
    const picks=names.map((name,index)=>{
      const pick=el('button',{type:'button',class:group,'aria-label':name,title:name,'aria-pressed':String((draft[key]||0)===index),'data-key':key+':'+index,onclick:()=>{
        if(key==='fx')fx=Object.keys(Atelier.fxNames)[index];else draft[key]=index;
        changed();
      }});
      draw(pick,index,name);
      return pick;
    });
    return el('div',{class:'pref-field'},el('span',{},label),el('div',{class:'swatches',role:'group','aria-label':label},picks));
  };
  const colors=choices('color',COLOR_NAMES,(pick,i)=>{if(i)pick.style.background=CARD_COLORS[i-1];else pick.append(glyph("star"))},'swatch','Cor do perfil');
  colors.firstChild.append(el("small",{class:"choice-value"}));
  const covers=choices('cover',COVER_NAMES,(pick,i,name)=>{pick.dataset.cover=String(i);pick.textContent=name},'cover-pick','Capa');
  const frames=choices('frame',FRAME_NAMES,(pick,i,name)=>{
    const sample=portrait({name:app.info.player_name,card:{color:1,frame:i}});
    pick.append(sample,el('small',{},name));
  },'frame-pick','Moldura da foto');
  const effects=choices('fx',Object.values(Atelier.fxNames),(pick,i,name)=>{pick.textContent=name},'fx-pick','Efeito da capa');
  effects.firstChild.append(el('small',{},motionAllowed()?'Só neste dispositivo':'Animações pausadas'));
  const avatars=el('div',{class:'avatar-options',role:'group','aria-label':'Avatares'},
    Atelier.names.map((name,i)=>el('button',{type:'button',class:'avatar-pick',title:name,'aria-label':name,'data-key':'avatar:'+i,
      onclick:async()=>{try{draft.photo=await Atelier.avatar(i);changed()}catch{toast('Não foi possível carregar o avatar.',true)}}},el('img',{alt:'',src:Atelier.source(i)}))));
  function customize(){
    let [model,tint]=(Atelier.match(draft.photo)||'0:0').split(':').map(Number);
    const face=el('img',{class:'custom-face',alt:''});
    const models=el('div',{class:'avatar-options'},Atelier.names.map((name,i)=>el('button',{type:'button',class:'avatar-pick',title:name,'aria-label':name,onclick:()=>{model=i;update()}},el('img',{alt:'',src:Atelier.source(i)}))));
    const palette=el('div',{class:'avatar-options'},Atelier.tints.map((color,i)=>el('button',{type:'button',class:'swatch',title:COLOR_NAMES[i+1],'aria-label':COLOR_NAMES[i+1],style:'background:'+color,onclick:()=>{tint=i;update()}})));
    function update(){
      face.src=Atelier.source(model,tint);face.alt=Atelier.names[model];
      [models,palette].forEach((row,j)=>[...row.children].forEach((b,i)=>b.setAttribute('aria-pressed',String(i===(j?tint:model)))));
    }
    update();
    modal('Criar avatar',el('div',{class:'customizer'},face,models,el('span',{},'Cor do avatar'),palette),close=>[
      button('Cancelar',close,'ghost'),button('Usar avatar',async()=>{
        try{const photo=await Atelier.avatar(model,tint);if(face.isConnected){draft.photo=photo;changed();close()}}
        catch{toast('Não foi possível criar o avatar.',true)}
      },'primary')]);
  }
  function styles(){
    const picks=el('div',{class:'styles-grid'});
    const list=el('div',{class:'style-list','aria-live':'polite'});
    const current=[draft.cover||0,draft.color||0,draft.frame||0,fx];
    const stash='aster:looks';
    let saved=[];
    try{
      saved=JSON.parse(localStorage.getItem(stash)||'[]').filter(row=>Array.isArray(row)&&row.length===4&&
        [COVER_NAMES,COLOR_NAMES,FRAME_NAMES].every((labels,i)=>Number.isInteger(row[i])&&labels[row[i]])&&Object.hasOwn(Atelier.fxNames,row[3]));
    }catch{}
    const use=([cover,color,frame,style])=>{
      Object.assign(draft,{cover,color,frame});fx=style;changed();close();
    };
    const store=rows=>{
      try{localStorage.setItem(stash,JSON.stringify(rows));saved=rows;draw()}
      catch{toast('Não foi possível guardar este estilo.',true)}
    };
    const pin=pictogram('heart','Guardar estilo atual',()=>store([current,...saved]),'text-link',{'data-key':'keep-look'});
    function draw(){
      pin.disabled=saved.some(row=>row.every((value,i)=>current[i]===value));
      pin.lastChild.textContent=pin.disabled?'Estilo já guardado':'Guardar estilo atual';
      list.replaceChildren(...saved.map((row,i)=>{
        const [cover,color,frame,style]=row;
        const name=COVER_NAMES[cover]+' · '+COLOR_NAMES[color];
        return el('div',{class:'style-row'},
          el('button',{class:'apply-look',type:'button',onclick:()=>use(row)},
            el('span',{'data-cover':cover,style:'--tint:'+(CARD_COLORS[color-1]||'var(--lilac)')}),
            el('span',{},name,el('small',{},FRAME_NAMES[frame]+' · '+Atelier.fxNames[style]))),
          iconAction('close','Retirar '+name+' dos favoritos',()=>{
            store(saved.filter(item=>item!==row));
            (list.children[i]?.lastChild||list.lastChild?.lastChild||pin).focus();
          },'forget:'+i));
      }));
    }
    draw();
    const close=modal('Estilos do perfil',[el('p',{class:'muted'},'Combine capa, cor, moldura e efeito sem alterar sua foto.'),picks,
      el('div',{class:'row spread saved-looks'},el('strong',{},'Favoritos'),pin),list],close=>[button('Fechar',close,'ghost')]);
    for(const [name,...row] of Atelier.sets){
      const [cover,color,frame,style]=row;
      const person={name:formName.value,card:{...draft,cover,color,frame}};
      picks.append(el('button',{type:'button','data-cover':cover,style:'--tint:'+cardColor(person),onclick:()=>use(row)},
        portrait(person),el('b',{},name),el('small',{},Atelier.fxNames[style])));
    }
    picks.firstChild.focus();
  }
  const phrase=el('input',{class:'input',id:'card-phrase',value:draft.phrase||"",maxLength:60,placeholder:'Uma frase sua','data-key':'phrase'});
  phrase.addEventListener('input',()=>{draft.phrase=phrase.value.trim();changed()});
  const favorite=el('select',{class:'input',id:'card-game','data-key':'favorite'});
  const fillGames=()=>{
    const names=new Set(app.games.filter(g=>!g.server).map(g=>g.name));
    if(draft.game)names.add(draft.game);
    favorite.replaceChildren(el('option',{value:''},'Nenhum'),
      ...[...names].sort((a,b)=>a.localeCompare(b,'pt-BR')).map(name=>el('option',{value:name},name)));
    favorite.value=draft.game;
  };
  fillGames();
  if(!app.games.length)call('list_games').then(games=>{if(games){app.games=games;fillGames()}});
  favorite.addEventListener('change',()=>{draft.game=favorite.value;changed()});
  changed();
  swap(main,el('div',{class:'space-page me'},
    pageTitle("Meu perfil",note,undo,save),
    el("div",{class:"profile-banner"},preview,lights,el("div",{class:"photo-buttons"},
      pictogram("modUpload","Alterar foto",()=>file.click(),"",{"data-key":"photo"}),removePhoto,file)),
    el("div",{class:"profile-columns"},
      el("section",{class:"edit-panel"},el("h2",{},glyph("user"),"Informações"),
        el('div',{class:'pref-field'},el('span',{},'Avatar',button('Personalizar',customize,'text-link')),avatars),
        el('label',{class:'pref-field'},el('span',{},'Nome para os amigos'),formName),
        el('label',{class:'pref-field'},el('span',{},'Frase',counter),phrase),
        el('label',{class:'pref-field'},el('span',{},'Jogo favorito'),favorite)),
      el("section",{class:"edit-panel look"},el("h2",{},glyph("star"),"Aparência",button("Estilos prontos",styles,"text-link")),covers,colors,frames,effects)),
    el("p",{class:"privacy-note"},glyph("info"),"Seus amigos recebem o perfil diretamente do seu PC. O servidor não armazena sua foto.")));
}

let settingsTab='audio';
function renderSettings(){
  backdrop(null);
  const url=el('input',{class:'input',id:'server-url',value:app.info.server_url,placeholder:'https://…workers.dev/sua-chave',maxLength:200,'data-key':'server',spellcheck:false});
  const save=pictogram('save','Salvar alterações',async()=>{
    save.disabled=true;
    if(await saveSettings({server_url:url.value.trim()})){toast('Alterações salvas.');await refreshNetwork()}
    changed();
  },'primary',{disabled:true});
  const changed=()=>{save.disabled=url.value.trim()===app.info.server_url};
  url.addEventListener('input',changed);
  const preference=(key,label,hint)=>{
    const input=el('input',{type:'checkbox',class:'switch',checked:app.info[key],'data-key':key,onchange:async()=>{
      const next={tray:app.info.tray,notify:app.info.notify,[key]:input.checked};
      try{await invoke('set_preferences',next);Object.assign(app.info,next)}catch(error){toast(error,true);input.checked=app.info[key]}
    }});
    return el('div',{class:'pref-block'},el('label',{class:'row spread pref'},label,input),el('p',{class:'muted small'},hint));
  };
  const connection=el('section',{class:'panel-content','aria-label':'Conexão e avisos'},
    el('h2',{},'Conexão e avisos'),
    preference('tray','Continuar na bandeja ao fechar','Fechar a janela deixa o app perto do relógio, para receber mensagens e convites.'),
    preference('notify','Avisos do Windows','Mensagem, pedido de amizade e convite de party, quando o app não está na frente.'),
    el('label',{class:'pref-field'},el('span',{},glyph('server'),'Endereço do servidor'),url,
      el('small',{},'Use o mesmo endereço dos seus amigos, com a chave de convite no fim. O servidor guarda os vínculos de amizade e os modpacks cifrados.')),
    save);
  const shortcut=(label,keys,pad)=>el('div',{class:'binding'},el('span',{},label),el('div',{},keys.map(k=>el('kbd',{},k))),pad?el('kbd',{},pad):null);
  const keys=el('section',{class:'panel-content','aria-label':'Controles'},el('h2',{},'Controles'),
    el('div',{class:'binding cap'},el('span',{},'Ação'),el('span',{},'Teclado'),el('span',{},'Controle')),
    shortcut('Navegar',['←','↑','↓','→'],'Direcional'),shortcut('Selecionar',['Enter'],'A'),shortcut('Voltar',['Esc'],'B'),
    shortcut('Trocar de aba',['Q','E'],'LB / RB'),shortcut('Favoritar',['F'],'X'),shortcut('Escolher como jogar',['J'],'Y'),
    shortcut('Buscar na tela atual',['Ctrl','K']),shortcut('Busca rápida',['Ctrl','P']),shortcut('Tela cheia',['F11']));
  const about=el('section',{class:'panel-content about','aria-label':'Sobre'},el('h2',{},'Sobre'),
    el('img',{src:document.querySelector('.brand img').src,alt:''}),el('h3',{},'ASTERLINK'),el('p',{},`Versão ${app.info.version} · Rosa Astral`),
    el('p',{},button('Procurar atualização',()=>lookForUpdate(true),'',{'data-key':'check-update'})),
    el('p',{},'Inspirado no r2modman de ebkr, sob licença MIT. Mods e capas vêm da Thunderstore.'),
    window.PREVIA?el('p',{},'Prévia com dados simulados. Os jogos e mods do seu PC não são alterados.'):null);
  const sound=station.controls();
  sound.classList.add('panel-content');
  sound.classList.remove('card');
  sound.setAttribute('aria-label','Som e movimento');
  const volume=sound.querySelector('.volume-row');
  const decorate=(row,key)=>{
    const text=row.querySelector('label')||row;
    const drawing=glyph(key); if(key==='motion')drawing.classList.remove('motion'); text.prepend(drawing);
  };
  decorate(volume,'volume');
  const toggles=sound.querySelectorAll('.pref');
  ['wave','motion','cinema'].forEach((key,i)=>decorate(toggles[i],key));
  const replay=sound.querySelector('.replay');
  replay.prepend(glyph('play'));
  sound.insertBefore(el('div',{class:'preview-open'},el('div',{},el('img',{alt:'',src:document.querySelector('.brand img').src}),el('span',{},'ASTERLINK')),replay),toggles[0]);
  const pages=[['audio','headphones','Som e movimento',sound],['connection','server','Conexão e avisos',connection],['keys','pad','Controles',keys],['about','info','Sobre',about]];
  const rail=el('div',{class:'preferences-list','aria-label':'Seções de ajustes',role:'group'});
  function select(tab){
    settingsTab=tab;
    pages.forEach(([key,,,panel],index)=>{
      const pick=rail.children[index];
      panel.hidden=key!==tab;
      if(key===tab)pick.setAttribute('aria-current','true');else pick.removeAttribute('aria-current');
    });
  }
  for(const [key,icon,name,panel] of pages){
    panel.id='options-'+key;
    const pick=pictogram(icon,name,()=>select(key),'choice',{'data-key':'section:'+key,'aria-controls':panel.id});
    rail.append(pick);
  }
  select(settingsTab);
  swap(main,el('div',{class:'space-page preferences'},
    pageTitle('Ajustes'),
    el('div',{class:'settings-layout'},rail,el('div',{class:'preference-body'},pages.map(p=>p[3])))));
}



/* ---------- busca rápida de desktop ---------- */
function quickFind() {
  if (closeModal || !app.info || station.open()) return;
  const input=el("input",{type:"text",role:"combobox","aria-label":"Busca rápida",autocomplete:"off",
    "aria-expanded":"true","aria-controls":"jump-results","aria-autocomplete":"list",placeholder:"Buscar jogo, modpack, amigo ou ação"});
  const results=el("div",{id:"jump-results",role:"listbox","aria-label":"Resultados"});
  const body=el("div",{class:"jump-body"},
    el("div",{class:"jump-input"},glyph("search"),input,el("kbd",{},"Esc")),results);
  const close=modal("Busca rápida",body,c=>[
    el("span",{},el("kbd",{},"↑ ↓")," Navegar"),el("span",{},el("kbd",{},"Enter")," Abrir"),
    button("Fechar",c,"ghost")]);
  const games=new Map(app.games.filter(g=>g.supported&&!g.server).map(g=>[g.id,g]));
  const entries=[];
  const add=(icon,title,detail,run,aliases="")=>entries.push({icon,title,detail,run,aliases});
  add("plus","Novo modpack","Ação",newModpack,"criar");
  add("add","Adicionar amigo","Ação",()=>app.info.network_error?show("friends"):addFriend(),"convite");
  const other=[...games.values()].filter(g=>!g.installed);
  if(other.length)add("folder","Localizar jogo","Ação",()=>locateGame(other),"pasta");
  const addGame=g=>add("pad",g.name,g.installed?"Instalado":"Catálogo",()=>openGame(g),g.search||"");
  for(const game of games.values())if(game.installed)addGame(game);
  for(const nav of document.querySelectorAll(".nav")) {
    const view=nav.dataset.view;
    add(view,[...nav.childNodes].find(n=>n.nodeType===3).textContent.trim(),"Navegação",()=>show(view));
  }
  for(const f of app.net.friends)add("send",f.name,"Conversar",()=>openChat(f),"amigo chat "+f.code);
  const groups=entries.length;
  other.forEach(addGame);
  let current=-1;
  const select = (index,scroll=true) => {
    const rows=results.querySelectorAll('[role="option"]');
    if(!rows.length)return;
    rows[current]?.setAttribute("aria-selected","false");
    current=(index+rows.length)%rows.length;
    const row=rows[current];
    row.setAttribute("aria-selected","true");
    input.setAttribute("aria-activedescendant",row.id);
    if(scroll)row.scrollIntoView({block:"nearest"});
  };
  const draw = () => {
    const query=normalizeGame(input.value);
    const found=entries.filter(e=>!query || normalizeGame(e.title).includes(query) || matches(input.value,e.title,e.detail,e.aliases));
    if(query) {
      const rank=e=>normalizeGame(e.title).startsWith(query)?0:normalizeGame(e.title).includes(query)?1:2;
      found.sort((a,b)=>rank(a)-rank(b));
    }
    const rows=found.map(({icon,title,detail,run},i)=>el("div",{
      role:"option",id:"jump-"+i,"aria-selected":"false",
      onpointermove:()=>{if(current!==i)select(i,false)},
      onmousedown:e=>e.preventDefault(),
      onclick:()=>{close();if(icon==="send"||icon==="add"||icon==="folder")run();else beforeLeavingConfig(run)}},
      glyph(icon),el("strong",{class:"clip grow"},title),el("small",{class:"clip"},detail),glyph("arrow")));
    results.replaceChildren(...rows);
    current=-1;
    input.removeAttribute("aria-activedescendant");
    if(rows.length)select(0);
    else results.append(el("p",{role:"status"},"Nenhum resultado. Tente outro nome."));
  };
  input.addEventListener("input",draw);
  input.addEventListener("keydown",event=>{
    if(event.isComposing)return;
    if(event.key==="Enter") {
      event.preventDefault();
      results.querySelector('[aria-selected="true"]')?.click();
    } else if(["ArrowDown","ArrowUp"].includes(event.key)){
      event.preventDefault();
      select(current+(event.key==="ArrowDown"?1:-1));
    }
  });
  draw();
  invoke("modpacks").then(packs=>{
    if(!body.isConnected)return;
    const additions=[];
    for(const pack of packs){
      const game=games.get(pack.game);
      if(game)additions.push({icon:"packs",title:pack.profile,detail:"Modpack · "+game.name,
        run:()=>openPack(game,pack.profile),aliases:"perfil"});
    }
    entries.splice(groups,0,...additions);
    if(current<=0)draw();
  }).catch(()=>{});
}

/* ---------- teclado e controle ---------- */

function focusable(scope) {
  return [...scope.querySelectorAll(":is(button, input, select, textarea, canvas[tabindex]):not(:disabled)")].filter(
    (n) => n.tabIndex >= 0 && !n.closest("[inert]") && n.getClientRects().length && getComputedStyle(n).visibility === "visible",
  );
}

// Com o foco na conversa aberta, as setas não escapam para o que está atrás.
const scope = () => modalRoot.querySelector(".modal") || (chatOpen && dock().contains(document.activeElement) ? dock() : document.body);

function focusFirst() {
  (focusable(modalRoot)[0] || focusable(main)[0] || focusable(document.body)[0])?.focus({ preventScroll: true });
}

/** Vai para o controle mais próximo na direção pedida. */
function move(dx, dy) {
  const current = document.activeElement;
  if (!current || current === document.body || !scope().contains(current)) return focusFirst();
  // Entre o menu e o painel, ir direto para onde a pessoa espera.
  if (dx > 0 && current.closest(".menu") && !matchMedia("(max-width:760px)").matches) {
    const first = focusable(document.getElementById("pane"))[0];
    if (first) return first.focus();
  }
  if(dx && current.type==="range"){
    current.value=Number(current.value)+dx*5;
    current.dispatchEvent(new Event("input"));current.dispatchEvent(new Event("change"));return;
  }
  if(dx && current.tagName==="SELECT"){step(current,dx);return}
  if (dx && current.matches('.shelf .tile')) {
    const neighbor = current.parentNode[dx>0?'nextElementSibling':'previousElementSibling']?.querySelector('.tile');
    if(neighbor && Math.abs(neighbor.offsetTop-current.offsetTop)<3 &&
      Math.abs(neighbor.getBoundingClientRect().top-current.getBoundingClientRect().top)<4) return neighbor.focus();
  }
  const from = current.getBoundingClientRect();
  let best = null;
  let bestScore = Infinity;
  for (const node of focusable(scope())) {
    if (node === current) continue;
    const to = node.getBoundingClientRect();
    // Distância entre as bordas no sentido do movimento e desalinhamento no outro eixo.
    const ahead = dx > 0 ? to.left - from.right : dx < 0 ? from.left - to.right : dy > 0 ? to.top - from.bottom : from.top - to.bottom;
    if (ahead < -4) continue;
    const gap = dx
      ? Math.max(0, to.top - from.bottom, from.top - to.bottom)
      : Math.max(0, to.left - from.right, from.left - to.right);
    const drift = dx
      ? Math.abs(to.top + to.height / 2 - (from.top + from.height / 2))
      : Math.abs(to.left + to.width / 2 - (from.left + from.width / 2));
    const score = Math.max(0, ahead) + gap * 4 + drift * 0.3;
    if (score < bestScore) {
      best = node;
      bestScore = score;
    }
  }
  if (dx < 0 && current.closest(".pane") && !best?.closest(".pane")) {
    best = main.querySelector(".entry.current") || best;
  }
  if (best) {
    best.focus({ preventScroll: true });
    best.scrollIntoView({ block: "nearest", inline: "nearest", behavior: motionAllowed() ? "smooth" : "instant" });
  }
}

const isText = (node) => node?.tagName === "TEXTAREA" || (node?.tagName === "INPUT" && !["checkbox", "radio","range"].includes(node.type));

function step(select, delta) {
  const next = (select.selectedIndex + delta + select.options.length) % select.options.length;
  select.selectedIndex = next;
  select.dispatchEvent(new Event("change"));
}

function activate() {
  const node = document.activeElement;
  if (!node || node === document.body) return focusFirst();
  if (node.tagName === "SELECT") step(node, 1);
  else if (isText(node)) toast("Para escrever, use o teclado.");
  else node.click();
}

function favoriteFocused(){
  document.activeElement?.closest('.poster, .gif-tile')?.querySelector('.fav, .gif-heart')?.click();
}
function hints(pad) {
  document.body.classList.toggle("using-pad",pad);
  const games=app.view==='games';
  const list=pad?[["✚","Mover"],["A","Abrir"],games?["X","Favoritar"]:["B","Voltar"],games?["Y","Jogar"]:["LB RB","Abas"]]:
     games?[["← ↑ ↓ →","Mover"],["Enter","Abrir"],["F","Favoritar"],["Ctrl K","Buscar"]]:
      [["← ↑ ↓ →","Mover"],["Enter","Selecionar"],["Esc","Voltar"],["Q E","Abas"]];
  document.getElementById("hints").replaceChildren(...list.map(([key,label])=>el("span",{},el("b",{},key),label)));
}


async function toggleFullscreen() {
  const current = window.__TAURI__.window.getCurrentWindow();
  await current.setFullscreen(!(await current.isFullscreen()));
}

function onKey(event) {
  // Com a lista aberta, as teclas são dela.
  if (event.defaultPrevented || event.isComposing || event.target.tagName === "OPTION") return;
  if((event.ctrlKey||event.metaKey) && event.key.toLowerCase()==="p"){
    event.preventDefault();
    if(!event.repeat)quickFind();
    return;
  }
  const field = !closeModal && main.querySelector('input[type="search"]');
  if(field?.offsetWidth && (event.ctrlKey||event.metaKey) && event.key.toLowerCase()==='k'){
    event.preventDefault();
    field.focus();field.select();
    if(app.view==="packs" || app.view==="games")main.scrollTop=0;
    return;
  }
  if(event.key==='Escape' && field?.value && !chatOpen && (app.view==='games'||event.target===field)){
    event.preventDefault();field.value='';field.dispatchEvent(new Event('input'));field.focus();station.play('back');return;
  }
  if(!closeModal && /^[fj]$/i.test(event.key) && !event.ctrlKey && !event.altKey && !event.metaKey &&
    !event.repeat && document.activeElement.closest('.poster')){
    event.preventDefault();
    if(event.key.toLowerCase()==="j") playFocused();
    else favoriteFocused();
    return;
  }
  if (closeModal && event.key === "Tab") {
    event.preventDefault();
    const box = scope();
    const fields = focusable(box);
    const index = fields.indexOf(document.activeElement);
    const next = event.shiftKey ? fields[index - 1] || fields.at(-1) : fields[index + 1] || fields[0];
    (next || box).focus();
    return;
  }
  if (document.body.classList.contains("using-pad")) hints(false);
  const node = document.activeElement;
  const typing = isText(node);
  const arrows = { ArrowUp: [0, -1], ArrowDown: [0, 1], ArrowLeft: [-1, 0], ArrowRight: [1, 0] };
  if (arrows[event.key]) {
    const [dx, dy] = arrows[event.key];
    // Num texto de várias linhas as setas são do cursor.
    if(node?.type==='range'||node?.tagName==='TEXTAREA'||(node?.tagName==='SELECT' && !event.altKey)||(typing && dx))return;
    event.preventDefault();
    if (node?.tagName === "SELECT" && dx) step(node, dx);
    else move(dx, dy);
  } else if (event.key === "Escape" || (event.key === "Backspace" && !typing)) {
    event.preventDefault();
    goBack();
  } else if (event.key === "Enter" && node?.type === "checkbox") {
    node.click();
  } else if (event.key === "F11") {
    event.preventDefault();
    toggleFullscreen();
  } else if (!typing && !event.ctrlKey && !event.altKey && /^[qe]$/i.test(event.key)) {
    changeTab(event.key.toLowerCase() === "q" ? -1 : 1);
  }
}

const playFocused = () => document.activeElement?.closest(".poster")?.querySelector(".quick-play")?.click();
const PAD = { 0: activate, 1: goBack, 2: favoriteFocused, 3: playFocused, 4: () => changeTab(-1), 5: () => changeTab(1), 12: () => move(0, -1), 13: () => move(0, 1), 14: () => move(-1, 0), 15: () => move(1, 0) };
const held = new Map();

// Só lê o controle enquanto há um ligado: olhar a cada quadro, sem controle,
// gastava processador à toa.
let padTimer = 0;
const anyPad = () => [...(navigator.getGamepads?.() || [])].find(Boolean);
const watchPad = () => (padTimer ||= setInterval(pollPad, 16));

function pollPad() {
  const now = performance.now();
  const pad = anyPad();
  if (!pad) {
    clearInterval(padTimer);
    padTimer = 0;
    held.clear();
    return;
  }
  // Com o jogo na frente, os botões não podem mexer no launcher.
  if (document.hasFocus()) {
    const down = new Set(pad.buttons.flatMap((b, i) => (b.pressed && PAD[i] ? [i] : [])));
    const [x = 0, y = 0] = pad.axes;
    if (x < -0.55) down.add(14);
    if (x > 0.55) down.add(15);
    if (y < -0.55) down.add(12);
    if (y > 0.55) down.add(13);
    for (const index of down) {
      const next = held.get(index);
      if (next !== undefined && (now < next || index < 12)) continue;
      if (!document.body.classList.contains("using-pad")) hints(true);
      held.set(index, now + (next === undefined ? 380 : 120));
      if(station.open())station.hide(true);else PAD[index]();
    }
    for (const index of [...held.keys()]) if (!down.has(index)) held.delete(index);
  } else {
    // Ao voltar o foco, um botão ainda apertado não conta como novo.
    pad.buttons.forEach((b, i) => b.pressed && held.set(i, Infinity));
  }
}

/* ---------- início ---------- */

function netLabel() {
  const node = document.getElementById("netstate");
  const { state } = app.net.status;
  const trouble = { unset: "○ Sem servidor", connecting: "○ Conectando...", replaced: "○ Aberto em outro PC", failed: "○ Sem conexão com o servidor" }[state];
  if (app.info.network_error) node.textContent = "Rede indisponível";
  else if (trouble) node.textContent = trouble;
  else if (!app.info.visible) node.textContent = "○ Invisível";
  else {
    const online=app.net.friends.filter(f=>f.online).length;
    node.textContent = online+' '+(online===1?'amigo online':'amigos online');
  }
  const settings=!!(trouble||app.info.network_error);
  node.title = settings ? "Abrir ajustes de conexão" : "Ver amigos";
  node.setAttribute("aria-label",node.textContent+" · "+node.title);
  node.onclick = () => {
    if (settings) settingsTab="connection";
    beforeLeavingConfig(()=>show(settings?"settings":"friends"));
  };
  node.classList.toggle('connected',!trouble&&!app.info.network_error&&app.info.visible);
}

function clock() {
  document.getElementById("clock").textContent = new Date().toLocaleTimeString("pt-BR", { hour: "2-digit", minute: "2-digit" });
}

/** Pedidos de amizade mais mensagens não vistas, na aba Amigos. */
function updateBadge() {
  const count = app.net.requests.length + app.net.friends.reduce((sum, f) => sum + f.unread, 0);
  const badge = document.getElementById("badge");
  badge.hidden = !count;
  badge.textContent = count;
}

// Guardado na bandeja: o que chegar não conta como visto.
let inTray = false;
const away = () => inTray || document.hidden;
/** Aviso do Windows. O Rust só mostra se a janela não estiver na frente. */
const windowsNotice = (title, body) => invoke("notify", { title, body }).catch(() => {});

/** A conferência do registro depois de o jogo abrir. */
function tellOwnMods(mods) {
  if (!hasTrouble(mods)) return;
  windowsNotice("Problema nos seus mods", troubleText(mods));
  // O aviso fica na tela até a pessoa fechar, sem passar por cima de outro.
  if (closeModal || app.busy) return toast(troubleText(mods), true);
  const list = (title, names) => names.length
    ? el("div", {}, el("b", {}, title), el("ul", { class: "trouble-list" }, names.map((name) => el("li", {}, name))))
    : null;
  modal("Problema nos mods", el("div", { class: "field" },
    el("p", { class: "muted small" }, `No perfil "${mods.profile}", pelo registro do BepInEx.`),
    list(REPEATING, mods.repeating || []),
    mods.repeating?.length ? el("p", { class: "muted small" }, "Para tirar, feche o jogo e desligue em Meus mods. Se o perfil segue um amigo, avise o dono do modpack.") : null,
    list("Não carregou", mods.failed),
    list("Deu erro", mods.errored)), (close) => [button("Entendi", close, "primary")]);
}

/* ---------- tela em dia sem F5 ---------- */

/** Refaz a tela aberta quando o que ela mostra mudou: convite, pedido aceito,
    modpack sincronizado. Com janela aberta, tarefa rodando ou alguém
    digitando, fica para a próxima. */
let checking = false;
async function keepFresh() {
  const typing = main.querySelector("input:not([type=checkbox]):focus, textarea:focus, select:focus");
  if (checking || app.busy || closeModal || typing || document.hidden) return;
  const [view, panel, profile] = [app.view, app.panel, app.profile];
  const game = app.game?.id;
  let fetch;
  if (view === "packs") fetch = [invoke("modpacks"), invoke("community_invites")];
  else if (view === "game" && panel === "installed") fetch = [invoke("installed", { game, profile }), invoke("profile_info", { game, profile })];
  else if (view === "game" && panel === "profile") fetch = [invoke("profiles", { game }), invoke("profile_info", { game, profile })];
  else return;
  checking = true;
  try {
    const data = await Promise.all(fetch);
    const moved = app.view !== view || app.panel !== panel || app.profile !== profile || closeModal || app.busy;
    if (moved || JSON.stringify(data) === app.shown) return;
    if (view === "packs") await renderPacks(data);
    else renderPanel();
  } catch {
    // O perfil pode ter sumido agora há pouco; a próxima volta acerta.
  } finally {
    checking = false;
  }
}

async function refreshNetwork() {
  if (app.info.network_error) return netLabel();
  const before = app.net.requests.length;
  app.net = await invoke("network");
  const requests = app.net.requests;
  if (app.networkReady && requests.length > before) {
    station.play('message');
    toast(`${requests.at(-1).name} quer ser seu amigo. Veja em Amigos.`);
    windowsNotice(requests.at(-1).name, "Quer ser seu amigo no ASTERLINK.");
  }
  chatNews();
  updateBadge();
  app.networkReady = true;
  netLabel();
  if (app.view === "friends") friendsLive();
}

async function start() {
  for (const nav of document.querySelectorAll(".nav")) {
    nav.addEventListener("click", () => beforeLeavingConfig(()=>show(nav.dataset.view)));
  }
  document.getElementById("fullscreen").addEventListener("click", toggleFullscreen);
  document.getElementById("jump").addEventListener("click",quickFind);
  document.addEventListener("keydown", onKey);
  document.addEventListener("mousedown", () => hints(false));
  document.getElementById("party").addEventListener("click", () => openParty());
  hints(false);
  clock();
  setInterval(clock, 10000);
  // O navegador só conta do controle depois do primeiro botão apertado.
  window.addEventListener("gamepadconnected", watchPad);
  if (anyPad()) watchPad();
  await listen("net-changed", () => refreshNetwork().then(refreshParty).then(() => app.drawPicks?.()).then(keepFresh).catch(() => {}));
  // Pega o que não vira evento.
  setInterval(keepFresh, 10000);
  await listen("party-changed", () => refreshParty());
  await listen("mods-checked", ({ payload }) => tellOwnMods(payload));
  await listen("tray", ({ payload }) => {
    inTray = payload;
    // De volta à frente: a conversa aberta agora foi vista.
    if (!inTray) refreshNetwork().catch(() => {});
  });
  // O mesmo para quem só tinha minimizado.
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden) refreshNetwork().catch(() => {});
  });
  await listen("progress", ({ payload: [done, total, name] }) => {
    const box = document.getElementById("progress");
    const track = box.querySelector(".progress-track");
    const percent = total > 0 ? Math.min(100, Math.max(0, done / total * 100)) : null;
    if (percent === null) track.removeAttribute("aria-valuenow");
    else track.setAttribute("aria-valuenow", String(Math.round(percent)));
    box.querySelector(".progress-fill").style.width = `${percent ?? 0}%`;
    box.hidden = false;
    box.querySelector(".progress-text").textContent = total > 0
      ? `Instalando ${Math.min(done + 1, total)} de ${total}: ${name}`
      : `Instalando ${name}`;
  });
  await listen("progress-end", () => {
    if (!app.busy) document.getElementById("progress").hidden = true;
  });
  await listen("synced", ({ payload: [game, profile, result] }) => {
    tellSync(profile, result);
    keepFresh();
  });
  await listen("community", ({ payload: [friend, profile, result] }) => {
    const did = [
      result.added.length ? `pôs ${result.added.join(", ")}` : "",
      result.removed.length ? `tirou ${result.removed.join(", ")}` : "",
      result.enabled.length ? `ligou ${result.enabled.join(", ")}` : "",
      result.disabled.length ? `desligou ${result.disabled.join(", ")}` : "",
      result.settings.length ? `mudou ${result.settings.join(", ")}` : "",
    ].filter(Boolean).join("; ");
    if (did) toast(`"${profile}": ${friend} ${did}.`);
    if (result.missing.length) toast(`Não entrou o que ${friend} pediu: ${result.missing.join(", ")}`, true);
    keepFresh();
  });
  await listen("invited", ({ payload: [profile, open] }) => {
    if(open)station.play('message');
    toast(open ? `Você foi convidado a pôr e tirar mods em "${profile}".` : `"${profile}": o convite para mexer no modpack foi retirado.`);
    keepFresh();
  });
  await listen("answered", () => keepFresh());
  await listen("sync-failed", ({ payload: [profile, message] }) => toast(`"${profile}": ${message}`, true));
  app.info = await invoke("get_state");
  if (!app.info.network_error) app.card = (await call("my_card")) || app.card;
  await refreshNetwork();
  show("games");
  await refreshParty();
  showNews();
  lookForUpdate();
  setInterval(lookForUpdate, 6 * 60 * 60 * 1000);
}

/* ---------- versão nova do app ---------- */

/** `asked`: a pessoa clicou em "Procurar atualização", então responde mesmo sem novidade. */
async function lookForUpdate(asked = false) {
  try {
    app.update = await invoke("check_update");
    const badge = document.getElementById("update");
    badge.hidden = !app.update;
    if (app.update) {
      badge.title = `Atualizar para ${app.update.version}`;
      badge.setAttribute('aria-label', badge.title);
      badge.replaceChildren(glyph('modDownload'), el('span', {}, badge.title));
      badge.onclick = installUpdate;
    } else if (asked) {
      toast("Você já está na versão mais nova.");
    }
  } catch (error) {
    // Sem internet ao abrir não é problema que mereça aviso.
    if (asked) toast(`Não consegui procurar atualização. ${error}`, true);
  }
}

function installUpdate() {
  const { version, installable } = app.update;
  if (!installable) return call("open_url", { url: "https://github.com/EmannuelVitor/AsterLink/releases/latest" });
  confirmBox(
    "Atualizar o ASTERLINK",
    `O app fecha, instala a versão ${version} e abre de novo. Seus perfis são mantidos.`,
    "Atualizar",
    () =>
      working(async () => {
        toast("Baixando a atualização...");
        await call("install_update");
      }),
  );
}

/* Sons locais. Não há reprodução ao passar o mouse. */
const station=(()=>{
  const read=(key,initial)=>{try{return localStorage.getItem('aster:'+key)??initial}catch{return initial}};
  const save=(key,value)=>{try{localStorage.setItem('aster:'+key,value)}catch{}};
  let mix=read('mix','soft')==='classic'?'classic':'soft';
  let clicks=read('clicks','1')==='1',alerts=read('alerts','1')==='1';
  const bank=clips=>Object.fromEntries(Object.entries({...clips,saved:clips.like,message:clips.enter}).map(([key,url])=>{
    const audio=new Audio(url);
    if(key==='message'){audio.preservesPitch=false;audio.playbackRate=1.26}
    return [key,audio];
  }));
  const banks={soft:bank(SOFT_CLIPS),classic:bank(CLIPS)};
  let sounds=banks[mix];
  let muted=read('muted','0')==='1',level=Math.max(0,Math.min(100,Number(read('level','62'))||0));
  let intro=read('intro','1')==='1';
  const soundButton=document.querySelector('#audio-switch');
  const splash=document.getElementById('splash');
  const skip=document.getElementById('skip');
  const logo=document.querySelector('.brand');
  const regions=['topbar','main','hints','chatdock','modal-root'].map(id=>document.getElementById(id));
  glyphs.volume='<path d="M3 9h4l5-4v14l-5-4H3zM16 8a6 6 0 0 1 0 8M19 5a10 10 0 0 1 0 14"/>';
  glyphs.silent='<path d="M3 9h4l5-4v14l-5-4H3zM16 9l6 6m0-6-6 6"/>';
  let timer,prior,returning=false,lastSound=null,introFrame;
  const sync=()=>{
    for(const [key,sound] of Object.entries(sounds)){
      sound.volume=muted?0:level/100*(key==='message' ? .75 : 1);
      if(muted || !level)sound.pause();
    }
    const on=!muted&&level>0;
    soundButton.title=on?'Silenciar efeitos':'Ativar efeitos';
    soundButton.setAttribute('aria-label',soundButton.title);
    soundButton.replaceChildren(glyph(on?'volume':'silent'));
    const output=document.querySelector('#sfx-val');
    if(output){
      output.textContent=muted?'Mudo':level+'%';
      const slider=document.querySelector('#sfx-volume');
      slider.value=level;
      slider.style.setProperty('--fill',level+'%');
      document.querySelector('#sfx-toggle').checked=on;
      document.querySelector('#listen-fx').disabled=!on;
      for(const input of document.querySelectorAll('.channels input'))input.disabled=!on;
    }
    save('level',level);save('muted',muted?'1':'0');
  }
  function play(type,preview=false){
    if(muted||!level||document.hidden||(!preview&&type!=='start'&&!(type==='message'?alerts:clicks)))return;
    const sound=sounds[type];
    if(!sound)return;
    if(lastSound && lastSound!==sound)lastSound.pause();
    lastSound=sound;
    sound.currentTime=0;
    sound.play().catch(()=>{});
  }
  const toggle=()=>{
    if(!level){level=50;muted=false}else muted=!muted;
    sync();if(!muted)play('tap',true);
  }
  soundButton.onclick=toggle;
  sync();
  const sky=splash.querySelector('.cosmos');
  let seed=111;
  const random=()=>((seed=(seed*16807)%2147483647)/2147483647);
  for(let i=0;i<178;i++){
    const dot=el('i',{style:'left:'+random()*100+'%;top:'+random()*100+'%;--dot:'+(i%15===0?6:random()*1.85+.5)+'px;opacity:'+(random()*.69+.24)});
    sky.append(dot);
  }
  const hide=(skipped=false)=>{
    if(splash.hidden)return;
    cancelAnimationFrame(introFrame);
    clearTimeout(timer);
    document.body.classList.remove('preparing');
    splash.hidden=true;
    document.body.classList.remove('opening');
    depth.reset();
    if(skipped)sounds.start.pause();
    regions.forEach(n=>n.inert=false);
    const target=returning?prior:(main.querySelector('.poster .tile,.catalog .tile')||main.querySelector('input,button'));
    if(target?.isConnected)target.focus({preventScroll:true});
  };
  function showIntro(manual=false){
    if(!motionAllowed() || (!manual&&!intro) || !splash.hidden || closeModal)return;
    returning=manual;prior=document.activeElement;
    regions.forEach(n=>n.inert=true);
    document.body.classList.add('opening');
    splash.hidden=false;
    skip.focus({preventScroll:true});
    const light=()=>{
      if(splash.hidden)return;
      document.body.classList.remove('preparing');
      clearTimeout(timer);
      // O primeiro desenho pode demorar com a GPU fria. Sincronize pelo avanço real da marca.
      const mark=splash.querySelector('.title-mark').getAnimations().find(a=>a.animationName==='beacon');
      const cue=()=>{
        if(splash.hidden)return;
        if(mark&&mark.currentTime===0&&mark.playState!=='idle'){
          introFrame=requestAnimationFrame(cue);return;
        }
        if(mark?.currentTime>250){
          for(const animation of splash.getAnimations({subtree:true})){
            if(animation instanceof CSSAnimation)animation.currentTime=0;
          }
        }
        play('start');
        clearTimeout(timer);
        timer=setTimeout(()=>hide(),3100);
      };
      timer=setTimeout(()=>hide(),5000);
      introFrame=requestAnimationFrame(cue);
    };
    if(manual)light();
    else {
      document.body.classList.add('preparing');
      timer=setTimeout(()=>hide(),4200);
      let previous,stable=0;
      const ready=now=>{
        if(!document.body.classList.contains('preparing'))return;
        stable=previous!==undefined&&now-previous<120?stable+1:0;
        if(stable>=2||now-started>1200){light();return}
        previous=now;
        introFrame=requestAnimationFrame(ready);
      };
      const started=performance.now();
      introFrame=requestAnimationFrame(ready);
    }
  }
  splash.addEventListener('animationend',e=>{if(e.animationName==='liftVeil')hide()});
  splash.onclick=()=>hide(true);
  document.addEventListener('keydown',e=>{
    if(splash.hidden)return;
    if(e.key==='Tab'){e.preventDefault();return}
    if(!e.altKey&&!e.ctrlKey&&!e.metaKey&&!e.shiftKey){
      e.preventDefault();e.stopImmediatePropagation();hide(true);
    }
  },true);
  logo.onclick=()=>beforeLeavingConfig(()=>show('games'));
  const motionLabels=()=>{
    logo.title='Biblioteca';
    logo.setAttribute('aria-label','ASTERLINK · '+logo.title);
    document.querySelectorAll('.replay').forEach(n=>n.disabled=!motionAllowed());
    const preference=document.querySelector('#motion-pref');
    if(preference){preference.disabled=systemMotion.matches;preference.checked=motionAllowed()}
    const parallax=document.getElementById('parallax');
    if(parallax)parallax.disabled=!motionAllowed();
    if(!motionAllowed())hide(true);
  };
  systemMotion.addEventListener('change',motionLabels);motionLabels();
  document.addEventListener('keydown',()=>document.body.classList.add('keyboard'),true);
  document.addEventListener('pointerdown',()=>document.body.classList.remove('keyboard'),true);
  function controls(){
    const volume=el('input',{type:'range',id:'sfx-volume',min:'0',max:'100',value:level,'aria-label':'Volume dos efeitos',style:'--fill:'+level+'%',
      oninput:e=>{level=Number(e.target.value);muted=level===0;sync()},onchange:()=>play('tap',true)});
    const style=el('select',{class:'input',id:'mix',onchange:e=>{
      for(const s of Object.values(sounds))s.pause();
      mix=e.target.value;sounds=banks[mix];save('mix',mix);sync();play('saved',true);
    }},el('option',{value:'soft'},'Suave'),el('option',{value:'classic'},'Original'));
    style.value=mix;
    const listen=pictogram('play','Ouvir',()=>play('saved',true),'ghost',{id:'listen-fx',disabled:muted||!level});
    const parallax=el('select',{class:'input',id:'parallax',disabled:!motionAllowed(),onchange:e=>depth.set(e.target.value)},
      ['Desligada','Sutil','Intensa'].map((label,i)=>el('option',{value:i},label)));
    parallax.value=depth.get();
    const channel=(label,key,checked,fn)=>el('label',{},el('input',{type:'checkbox',checked,disabled:muted||!level,onchange:e=>{
      const enabled=e.target.checked;fn(enabled);save(key,enabled?'1':'0');
      if(enabled)play(key==='clicks'?'tap':'message');
    }}),label);
    const toggleSwitch=(label,checked,fn,id='')=>el('label',{class:'row spread pref'},label,el('input',{type:'checkbox',class:'switch',id,checked,onchange:fn}));
    const playAgain=button('Rever abertura',()=>showIntro(true),'replay',{disabled:!motionAllowed()});
    const motion=toggleSwitch('Animações',motionAllowed(),e=>{
      userPaused=!e.target.checked;save('paused',userPaused?'1':'0');reflectMotion();motionLabels();
    },'motion-pref');
    motion.lastChild.disabled=systemMotion.matches;
    return el('section',{class:'card sound-prefs'},
      el('h2',{},'Som e movimento'),
      toggleSwitch('Efeitos sonoros',!muted&&!!level,toggle,'sfx-toggle'),
      el('div',{class:'volume-row'},el('label',{htmlFor:'sfx-volume'},'Volume'),volume,el('output',{id:'sfx-val',htmlFor:'sfx-volume'},muted?'Mudo':level+'%')),
      el('div',{class:'mix-row'},el('label',{htmlFor:'mix'},glyph('headphones'),'Estilo de som'),style,listen),
      el('div',{class:'channels'},channel('Navegação e ações','clicks',clicks,b=>clicks=b),channel('Mensagens e convites','alerts',alerts,b=>alerts=b)),
      motion,systemMotion.matches?el('p',{class:'muted small'},'O sistema está configurado para reduzir o movimento.'):null,
      el('div',{class:'mix-row'},el('label',{htmlFor:'parallax'},glyph('star'),'Paralaxe'),parallax),
      toggleSwitch('Mostrar abertura ao iniciar',intro,e=>{intro=e.target.checked;save('intro',intro?'1':'0')}),
      playAgain
    );
  }
  document.addEventListener('click',e=>{
    const btn=e.target.closest('button');
    if(!btn||btn.disabled||btn.closest('#splash,.welcome')||btn.matches('#audio-switch,.replay,.brand,.fav,.profile-save,#listen-fx'))return;
    if(btn.matches('.tile,.play'))play('enter');
    else if(btn.matches('.scenes button:not(.motion),.nav'))play('slide');
    else if(btn.dataset.key==='Voltar'||btn.matches('.ghost'))play('back');
    else play('tap');
  },true);
  document.addEventListener('change',e=>{
    if(e.target.matches('.switch:not(#sfx-toggle),select:not(#mix)'))play(e.target.type==='checkbox'&&!e.target.checked?'back':'tap');
  });
  return {play,showIntro,hide,controls,motionLabels,open:()=>!splash.hidden};
})();

station.showIntro();
start().catch((error) => toast(error, true));
