"use strict";

/* ---------- novidades da versão ---------- */

// Trocar a cada versão: um teste em src-tauri/src/main.rs confere o número.
const NEWS = {
  version: "1.2.0",
  groups: [
    ["Modpacks", [
      "Modpack comunitário: amigos convidados põem, tiram e trocam a versão dos mods. Convide na aba Perfil do jogo.",
      "Criar, duplicar e apagar em Seus modpacks, com um menu por jogo.",
      "Exportar código, para quem usa o r2modman.",
    ]],
    ["Mods", [
      "Busca em Meus mods e filtro por categoria em Buscar mods.",
      "O botão Versão instala uma versão anterior, que fica presa nela.",
      "Editor das configurações dos mods.",
    ]],
    ["Amigos e chat", [
      "Sugira um mod a um amigo pelo avião de papel. Ele chega no chat com o botão de instalar.",
      "Os mods sugeridos também aparecem no alto de Buscar mods.",
      "O chat recolhido fica na barra de baixo, sem flutuar.",
    ]],
    ["Party e correções", [
      "Só um mod que não carregou segura os convidados. Erro no registro apenas avisa.",
      "O aviso \"Seus mods\" sai quando os mods mudam ou o jogo abre de novo.",
      "O convidado não fica mais esperando depois que o anfitrião clica em Jogar.",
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
