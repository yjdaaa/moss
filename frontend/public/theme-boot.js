(function () {
  var pref = "auto";
  try {
    var stored = window.localStorage.getItem("moss_theme");
    if (stored === "light" || stored === "dark" || stored === "auto") {
      pref = stored;
    }
  } catch (_err) {
    // 隐私模式或受限环境禁止访问 localStorage 时沿用自动
  }
  var systemDark =
    typeof window.matchMedia === "function" &&
    window.matchMedia("(prefers-color-scheme: dark)").matches;
  var theme = pref === "auto" ? (systemDark ? "dark" : "light") : pref;
  var isPhone =
    typeof window.matchMedia === "function" &&
    window.matchMedia("(pointer: coarse)").matches &&
    (window.innerWidth <= 900 || window.innerHeight <= 500);
  var bg = theme === "dark" ? (isPhone ? "#000000" : "#09090B") : "#F2F2F7";
  var root = document.documentElement;
  root.dataset.theme = theme;
  root.style.backgroundColor = bg;
  var meta = document.querySelector('meta[name="theme-color"]');
  if (meta) {
    meta.setAttribute("content", bg);
  }
})();
