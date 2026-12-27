// Starts the app; bundled with wasm-bindgen's glue by build.ts.
import init from "@mothr/glue";

const note = document.getElementById("loading");
const wasm = document.currentScript?.dataset.wasm ?? "/web/mothr.wasm";
init({ module_or_path: wasm }).then(
  () => note?.remove(),
  (e) => {
    console.error(e);
    if (note) note.textContent = `Mothr couldn't start in this browser: ${e}`;
  },
);
