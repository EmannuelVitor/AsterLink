"use strict";

/* ---------- party ---------- */

const PARTY_STEPS = {
  invited: "convite enviado",
  preparing: "preparando o modpack",
  ready: "tudo pronto",
  playing: "jogando",
  no_game: "sem o jogo",
  left: "saiu",
};
let partyBody = null;
const seenInvites = new Set();
// O que já foi avisado sobre os mods de cada convidado.
const toldMods = new Map();
const trusting = new Set();
let codeDraft = "";

async function refreshParty() {
  let screen;
  try {
    screen = await invoke("party_screen");
  } catch {
    return;
  }
  const before = app.party.party;
  app.party = screen;
  tellGuestMods(screen.party);
  const invite = screen.invites[0];
  const chip = document.getElementById("party");
  chip.hidden = !screen.party && !invite;
  chip.textContent = screen.party ? `Party · ${screen.game_name}` : invite ? `Convite de ${invite.host_name}` : "";
  chip.title = chip.textContent;
  if (before && !before.hosting && !screen.party) {
    codeDraft = "";
    toast("A party acabou.");
  }
  if (partyBody?.isConnected) drawParty();
  if (invite && !seenInvites.has(invite.party)) {
    seenInvites.add(invite.party);
    station.play('message');
    windowsNotice(invite.host_name, `Chamou você para jogar ${invite.game_name}.`);
    // Sem passar por cima do que a pessoa está fazendo.
    if (!closeModal && !app.busy) openParty();
    else if (!partyBody?.isConnected) toast(`${invite.host_name} chamou você para jogar ${invite.game_name}.`);
  }
  // O menu do jogo troca entre "Criar party" e "Party".
  const entry = main.querySelector('[data-party-entry]');
  if (entry) entry.firstChild.textContent = screen.party ? "Party" : "Criar party";
}

function openParty() {
  partyBody = el("div", { class: "field" });
  modal("Party", partyBody, (close) => [button("Fechar", close, "ghost")]);
  drawParty();
  partyBody.querySelector("button")?.focus();
}

const partyCall = async (command, args) => {
  await call(command, args);
  await refreshParty();
};

const hasTrouble = (mods) => Boolean(mods && (mods.failed.length || mods.errored.length || mods.repeating?.length));
const REPEATING = "Repetindo erro, pode derrubar o FPS";

/** Uma frase: quem não carregou e quem deu erro. */
function troubleText(mods) {
  const parts = [];
  // O que pesa no jogo vem primeiro: o aviso do Windows corta o fim.
  if (mods.repeating?.length) parts.push(`${REPEATING}: ${mods.repeating.join(", ")}`);
  if (mods.failed.length) parts.push(`Não carregou: ${mods.failed.join(", ")}`);
  if (mods.errored.length) parts.push(`Deu erro: ${mods.errored.join(", ")}`);
  return parts.join(". ");
}

function modsLine(mods) {
  if (!mods) return null;
  if (!hasTrouble(mods)) return el("p", { class: "muted small" }, "Mods carregados sem erro.");
  return el("div", { class: "trouble small" },
    mods.repeating?.length ? el("p", {}, el("b", {}, `${REPEATING}: `), mods.repeating.join(", ")) : null,
    mods.failed.length ? el("p", {}, el("b", {}, "Não carregou: "), mods.failed.join(", ")) : null,
    mods.errored.length ? el("p", {}, el("b", {}, "Deu erro: "), mods.errored.join(", ")) : null);
}

/** No anfitrião: avisa quando o mod de um convidado falha. */
function tellGuestMods(party) {
  if (!party?.hosting) return toldMods.clear();
  for (const member of party.members) {
    const key = `${party.id}:${member.id}`;
    // Consertado: se o problema voltar, avisa de novo.
    if (!hasTrouble(member.mods)) { toldMods.delete(key); continue; }
    const text = troubleText(member.mods);
    if (toldMods.get(key) === text) continue;
    toldMods.set(key, text);
    toast(`Mods de ${member.name}: ${text}`, true);
    windowsNotice(`Problema nos mods de ${member.name}`, text);
  }
}

function memberList(members) {
  return el(
    "div",
    { class: "list" },
    members.map((m) =>
      el(
        "div",
        { class: "item" },
        el("div", { class: "grow" }, m.name, modsLine(m.mods)),
        el("span", { class: `chip ${m.step === "ready" || m.step === "playing" ? "on" : ""} ${m.step === "no_game" ? "warn" : ""}` }, PARTY_STEPS[m.step]),
      ),
    ),
  );
}

/** O resultado da conferência deste PC. */
function ownMods(party) {
  if (!party.mods) return null;
  return el("div", {}, el("b", { class: "small" }, "Seus mods"), modsLine(party.mods));
}

function inviteCard(invite) {
  const trust = el("input", {
    type: "checkbox",
    class: "switch",
    checked: trusting.has(invite.party),
    "data-key": `trust:${invite.party}`,
    onchange: () => (trust.checked ? trusting.add(invite.party) : trusting.delete(invite.party)),
  });
  return el(
    "div",
    { class: "card" },
    el("b", {}, `${invite.host_name} chamou você para jogar ${invite.game_name}`),
    el("p", { class: "muted small" }, `Um perfil seu vai acompanhar o "${invite.profile}" de ${invite.host_name}. Os seus outros perfis não mudam.`),
    el(
      "label",
      { class: "notice row" },
      trust,
      el("span", { class: "grow" }, `Confio nos arquivos de ${invite.host_name}: aceitar mods de fora da Thunderstore, que vêm do PC dessa pessoa. São programas que vão rodar no seu PC.`),
    ),
    el(
      "div",
      { class: "row", style: "margin-top:.8rem" },
      button("Entrar", () => partyCall("party_accept", { party: invite.party, trust: trusting.has(invite.party) }), "primary", { "data-key": `join:${invite.party}` }),
      button("Recusar", () => partyCall("party_decline", { party: invite.party }), "ghost", { "data-key": `no:${invite.party}` }),
    ),
  );
}

const NOTICE_ICONS = {
  wait: '<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3.5 2"/>',
  alert: '<path d="M12 3 2.5 20h19Z"/><path d="M12 10v4.5M12 17.4v.1"/>',
};

/** Um aviso com símbolo, título e, se preciso, o que dá para fazer. */
function noticeCard(kind, title, text, action) {
  let icon;
  if (kind === "busy") {
    icon = el("span", { class: "notice-ring" });
  } else {
    icon = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    for (const [key, value] of Object.entries({ viewBox: "0 0 24 24", fill: "none", stroke: "currentColor", "stroke-width": 1.8, "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true" })) icon.setAttribute(key, value);
    icon.innerHTML = NOTICE_ICONS[kind];
  }
  return el(
    "div",
    { class: `party-notice ${kind}`, role: "status" },
    el("span", { class: "notice-icon" }, icon),
    el("div", { class: "notice-body" }, el("b", {}, title), el("span", {}, text), action ?? null),
  );
}

function hostView({ party, game_name, note, checking, held }) {
  const here = new Set(party.members.filter((m) => m.step !== "left").map((m) => m.id));
  const others = app.net.friends.filter((f) => f.online && !here.has(f.id));
  const code = el("input", {
    class: "input",
    style: "width:100%",
    maxLength: 32,
    value: codeDraft || party.code,
    placeholder: "Código da sala (só se precisar)",
    "data-key": "party-code",
    oninput: () => (codeDraft = code.value),
  });
  return [
    el("b", {}, `Sua party · ${game_name}`),
    el("p", { class: "muted small" }, `Clique em ▶ Jogar no perfil "${party.profile}" e crie a sala no jogo. O jogo dos amigos abre sozinho depois que os seus mods carregarem.`),
    note ? el("p", { class: "notice" }, note) : null,
    checking ? noticeCard("busy", "Conferindo os seus mods", "Os amigos são chamados quando terminar.") : null,
    held
      ? noticeCard(
          "alert",
          held,
          "Os amigos seguem esperando. Corrija e abra o jogo de novo, ou use Chamar assim mesmo.",
          button("Chamar assim mesmo", () => partyCall("party_start_anyway"), "", { "data-key": "start-anyway" }),
        )
      : null,
    ownMods(party),
    party.members.length ? memberList(party.members) : el("p", { class: "muted" }, "Ninguém chamado ainda."),
    others.length
      ? el("div", { class: "row" }, others.map((f) => button(`Chamar ${f.name}`, () => partyCall("party_invite", { friend: f.id }), "", { "data-key": `call:${f.id}` })))
      : null,
    el("div", { class: "row" }, el("div", { class: "grow" }, code), button("Enviar código", () => partyCall("party_code", { code: code.value }), "", { "data-key": "send-code" })),
    el("div", { class: "row" }, button("Encerrar party", () => confirmBox("Encerrar party", "Os convidados saem da party. Quem já está na sala continua jogando.", "Encerrar", () => partyCall("party_leave")), "danger", { "data-key": "end-party" })),
  ];
}

function guestStatus({ party, room, automatic }) {
  if (party.step === "no_game") return "Não achei o jogo neste PC.";
  if (party.step === "preparing") return "Preparando o modpack...";
  if (!room) return "Esperando a sala do anfitrião...";
  return automatic
    ? "Sala encontrada. O pedido de entrada vai sozinho quando o jogo chegar ao menu."
    : "Sala encontrada. Com o jogo no menu, clique em Entrar na sala.";
}

function guestView(screen) {
  const { party, game_name, note, room, profile } = screen;
  const prepared = party.step === "ready" || party.step === "playing";
  // Enquanto o anfitrião não passa na conferência dos mods.
  const waiting = prepared && !party.started;
  const code = el("input", { class: "input", style: "width:100%", readOnly: true, value: party.code, "data-key": "party-code-shown" });
  return [
    el("b", {}, `Party de ${party.host_name} · ${game_name}`),
    waiting
      ? noticeCard("wait", "Aguardando o host abrir o jogo, por favor aguarde.", "Essa verificação impede que todos iniciem um modpack com erro.")
      : el("p", {}, guestStatus(screen)),
    profile ? el("p", { class: "muted small" }, `Seu perfil nesta party: "${profile}".`) : null,
    note ? el("p", { class: "notice" }, note) : null,
    ownMods(party),
    memberList(party.members),
    party.code ? el("div", { class: "row" }, el("div", { class: "grow" }, code), button("Copiar", () => copyText(code), "", { "data-key": "copy-code" })) : null,
    el(
      "div",
      { class: "row" },
      room && prepared ? button("Entrar na sala", () => partyCall("party_enter"), "primary", { "data-key": "enter-room" }) : null,
      prepared && party.started ? button("Abrir o jogo", () => partyCall("party_open"), "", { "data-key": "open-game" }) : null,
      party.step === "preparing" && note ? button("Tentar de novo", () => partyCall("party_retry"), "primary", { "data-key": "retry" }) : null,
      button("Sair da party", () => partyCall("party_leave"), "ghost", { "data-key": "leave-party" }),
    ),
  ];
}

function drawParty() {
  const screen = app.party;
  let content;
  if (screen.party) content = screen.party.hosting ? hostView(screen) : guestView(screen);
  else if (screen.invites.length) content = screen.invites.map(inviteCard);
  else content = [el("p", {}, "Nenhuma party agora.")];
  swap(partyBody, ...content);
}

/** Botão do menu do jogo. */
function partyFromGame() {
  const game = app.game;
  if (app.party.party || app.party.invites.length) return openParty();
  const trouble = serverTrouble();
  const online = app.net.friends.filter((f) => f.online);
  if (trouble || !online.length) {
    return modal("Criar party", el("p", {}, trouble || "Nenhum amigo online agora."), (close) => [button("Fechar", close, "ghost")]);
  }
  const room = app.info.max_party;
  const choices = online.map((friend, i) => {
    // Só cabem tantos numa party: os que passam começam desmarcados.
    const box = el("input", { type: "checkbox", class: "switch", checked: i < room, "data-key": `invite:${friend.id}` });
    return { friend, box, row: el("label", { class: "row" }, box, friend.name) };
  });
  const profile = app.profile;
  modal(
    `Criar party · ${game.name}`,
    el(
      "div",
      { class: "field" },
      el("p", { class: "muted small" }, `Quem for chamado entra com o perfil "${profile}". Enquanto a party durar, ele fica compartilhado com todos os seus amigos.`),
      online.length > room ? el("p", { class: "muted small" }, `Cabem até ${room} por party.`) : null,
      choices.map((c) => c.row),
    ),
    (close) => [
      button("Cancelar", close, "ghost"),
      button("Chamar", () => {
        const friends = choices.filter((c) => c.box.checked).map((c) => c.friend.id);
        close();
        working(async () => {
          const failed = await call("party_create", { game: game.id, profile, friends });
          if (failed === undefined) return;
          failed.forEach((message) => toast(message, true));
          codeDraft = "";
          await refreshParty();
          openParty();
        });
      }, "primary"),
    ],
  );
}
