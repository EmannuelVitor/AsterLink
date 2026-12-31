"use strict";

/* ---------- novidades da versão ---------- */

// Trocar a cada versão: um teste em src-tauri/src/main.rs confere o número.
const NEWS = {
  version: "1.4.0",
  groups: [
    ["Aviso de mod com erro", [
      "Se um mod repetir erro sem parar durante a partida, o app diz o nome dele, na tela e pelo Windows. É o tipo de problema que costuma derrubar o FPS.",
      "Vale para o jogo aberto pelo AsterLink, com o app aberto.",
      "Numa party, o anfitrião também fica sabendo, se os dois estiverem nesta versão.",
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
