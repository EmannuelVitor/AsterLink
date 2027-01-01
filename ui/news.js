"use strict";

/* ---------- novidades da versão ---------- */

// Trocar a cada versão: um teste em src-tauri/src/main.rs confere o número.
const NEWS = {
  version: "1.6.0",
  groups: [
    ["Tela nova", [
      "Visual refeito, com fonte, fundos e sons novos.",
      "Ctrl + P abre a busca rápida de jogo, modpack, amigo ou ação.",
      "Na Biblioteca dá para jogar direto pela capa do jogo.",
      "As conversas começam recolhidas no canto.",
    ]],
    ["Mods e modpacks", [
      "Modpacks mostra a lista de um lado e os mods do escolhido do outro.",
      "Importar código agora fica também na aba Modpacks.",
      "Meus mods filtra os ativos, os inativos e os que têm atualização.",
        "No modpack comunitário, os convidados agora ligam e desligam mods. O dono e os convidados precisam desta versão.",
        "Aviso ao desligar um mod de que outros dependem, e em Meus mods quando falta uma dependência ou ela está desligada.",
    ]],
    ["Amigos e perfil", [
      "Amigos separados em Todos, Online e Pedidos, com busca.",
      "Perfil com avatares prontos, recorte da foto e efeitos de capa. O efeito aparece só no seu PC.",
      "Em Ajustes dá para escolher o estilo de som e a paralaxe.",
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
