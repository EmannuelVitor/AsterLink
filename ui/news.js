"use strict";

/* ---------- novidades da versão ---------- */

// Trocar a cada versão: um teste em src-tauri/src/main.rs confere o número.
const NEWS = {
  version: "1.3.0",
  groups: [
    ["Modpack comunitário", [
      "Convidados podem pôr mods de um .zip, se o dono marcar \"Aceitar .zip dos convidados\" no convite. Vem desligado.",
      "Em Seus modpacks há o filtro Comunitários, e os convites aparecem ali com o botão Seguir.",
      "Para convidar, use também o botão Mais em Seus modpacks.",
    ]],
    ["Telas", [
      "Seus modpacks, Meus mods e Perfil se atualizam sozinhos quando chega um convite ou uma mudança.",
      "O dono e os convidados precisam desta versão para o .zip funcionar.",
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
