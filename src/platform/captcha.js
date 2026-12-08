// Adapté de Serein (crates/platform/src/captcha.js), © 2026 Serein contributors, MIT OR Apache-2.0, repris sous MIT.
// Script d'amorce de la vue de vérification : charge le widget hCaptcha, rend le défi
// à la personne, et rend UN message à Ferrocord (préfixé de la capacité de cette vue).
(() => {
  "use strict";
  if (window !== window.top || location.href !== "https://discord.com/channels/@me") return;
  const config = __FERROCORD_CAPTCHA_CONFIG__;
  let finished = false;
  document.addEventListener("keydown", event => {
    if (event.key === "Escape") send("cancelled");
  });
  function send(kind, value = "") {
    if (finished) return;
    finished = true;
    window.ipc.postMessage(config.capability + kind + ":" + value);
  }
  document.addEventListener("DOMContentLoaded", () => {
    const status = document.getElementById("status");
    const button = document.getElementById("verify");
    const fail = () => {
      status.textContent = config.text.error;
      send("error");
    };
    window.ferrocordCaptchaLoaded = () => {
      try {
        const widget = window.hcaptcha.render("captcha", {
          sitekey: config.sitekey,
          theme: config.dark ? "dark" : "light",
          size: config.invisible ? "invisible" : (window.innerWidth < 330 ? "compact" : "normal"),
          callback: value => {
            if (typeof value !== "string" || value.length < 1 || value.length > 8192 || !/^[\x21-\x7e]+$/.test(value)) return fail();
            status.textContent = config.text.verified;
            send("verified", value);
          },
          "expired-callback": () => send("expired"),
          "chalexpired-callback": () => send("expired"),
          "error-callback": fail
        });
        // Les données d'entreprise du service (rqdata) passent par setData.
        if (config.rqdata) window.hcaptcha.setData(widget, {rqdata: config.rqdata});
        status.textContent = config.text.complete;
        if (config.invisible) {
          button.hidden = false;
          button.addEventListener("click", () => {
            try {
              if (config.rqdata) window.hcaptcha.setData(widget, {rqdata: config.rqdata});
              window.hcaptcha.execute(widget);
            } catch (_) { fail(); }
          });
        }
      } catch (_) { fail(); }
    };
    const script = document.createElement("script");
    script.src = "https://js.hcaptcha.com/1/api.js?onload=ferrocordCaptchaLoaded&render=explicit&recaptchacompat=off";
    script.async = true;
    script.onerror = fail;
    document.head.appendChild(script);
  }, {once: true});
})();
