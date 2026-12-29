"use strict";

const { invoke } = window.__TAURI__.core;
const current = window.__TAURI__.window.getCurrentWindow();
const byId = (id) => document.getElementById(id);

let folder = "";
let installed = null;
let version = "";
let done = false;

function say(message, error = false) {
  const status = byId("status");
  status.textContent = message;
  status.classList.toggle("error", error);
}

function showFolder() {
  // O sinal mantém as barras no lugar quando o texto é cortado pela esquerda.
  byId("folder").textContent = "\u200e" + folder;
  byId("folder").title = folder;
}

function label() {
  if (!installed) return "Instalar";
  return installed === version ? "Reinstalar" : "Atualizar";
}

async function install() {
  const action = byId("action");
  action.disabled = byId("change").disabled = byId("close").disabled = true;
  action.textContent = "Instalando…";
  byId("where").hidden = true;
  byId("bar").hidden = false;
  say("");
  try {
    await invoke("install", { folder });
    done = true;
    byId("tagline").textContent = "Pronto! O ASTERLINK está instalado.";
    say("Os atalhos ficam na área de trabalho e no menu Iniciar.");
    action.textContent = "Abrir ASTERLINK";
  } catch (error) {
    say(String(error), true);
    byId("where").hidden = false;
    action.textContent = "Tentar de novo";
  }
  byId("bar").hidden = true;
  action.disabled = byId("change").disabled = byId("close").disabled = false;
  action.focus();
}

async function start() {
  byId("minimize").addEventListener("click", () => current.minimize());
  byId("close").addEventListener("click", () => current.close());
  byId("change").addEventListener("click", async () => {
    const chosen = await invoke("choose_folder");
    if (!chosen) return;
    folder = chosen;
    showFolder();
    say("");
  });
  byId("action").addEventListener("click", () => {
    if (done) invoke("open_app", { folder }).catch((error) => say(String(error), true));
    else install();
  });
  ({ folder, installed, version } = await invoke("info"));
  showFolder();
  byId("version").textContent = installed && installed !== version ? `${installed} → ${version}` : `Versão ${version}`;
  if (installed) say("Seus perfis e mods são mantidos.");
  byId("action").textContent = label();
  byId("action").disabled = false;
  byId("action").focus();
}

start().catch((error) => say(String(error), true));
