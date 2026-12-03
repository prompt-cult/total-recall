// The site ships three themes — light, navy and ayu. mdBook's bundled theme
// menu also lists coal and rust; they are unstyled here and removed from the
// picker so it offers exactly what the site carries. The default (and the
// Auto pick under a dark system preference, via preferred-dark-theme) is
// ayu, set in book.toml.
(function () {
    "use strict";
    function pruneThemeList() {
        ["coal", "rust"].forEach(function (theme) {
            var entry = document.getElementById("mdbook-theme-" + theme);
            if (entry && entry.parentElement) {
                entry.parentElement.remove();
            }
        });
    }
    if (document.readyState === "loading") {
        document.addEventListener("DOMContentLoaded", pruneThemeList);
    } else {
        pruneThemeList();
    }
})();
