"use strict";

/* ---------- novidades da versão ---------- */

// Trocar a cada versão: um teste em src-tauri/src/main.rs confere o número.
const NEWS = {
  version: "1.5.0",
  groups: [
    ["Modpack comunitário", [
      "Quem você convida agora muda as configurações dos mods também, em Meus mods, Configurações dos mods. Vale para todos depois que o app do dono aplica, com o app aberto e o jogo fechado.",
      "O convidado muda pelos campos. Ligar e desligar mod continua só com o dono.",
      "Pedir muitos mods de uma vez não fica mais parado sem chegar ao dono.",
      "O dono e os convidados precisam desta versão.",
    ]],
  ],
};

/** Uma vez por versão, depois da abertura e sem passar por cima de outra janela. */
function showNews() {
  if (NEWS.version !== app.info.version) return;
  if (localStorage.getItem("asterlink.news") === NEWS.version) return;
  if (station.open() || closeModal || app.busy) return setTimeout(showNews, 500);
  const group = ([title, items]) =>
    el("section", {}, el("h2", {}, title), el("ul", {}, items.map((item) => el("li", {}, item))));
  modal(
    `Novidades da versão ${NEWS.version}`,
    el("div", { class: "news" }, NEWS.groups.map(group)),
    (close) => [button("Entendi", close, "primary")],
  );
  localStorage.setItem("asterlink.news", NEWS.version);
}
