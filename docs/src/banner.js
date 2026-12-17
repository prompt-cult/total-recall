(function () {
    "use strict";
    var scriptUrl = document.currentScript && document.currentScript.src;
    // mdBook keeps the configured docs/src prefix in the generated script URL.
    var assetBase = scriptUrl ? new URL("../../", scriptUrl).href : document.baseURI;
    function installBanner() {
        var content = document.querySelector(".content");
        if (!content || document.querySelector(".total-recall-banner")) return;
        var banner = document.createElement("div");
        banner.className = "total-recall-banner";
        var image = document.createElement("img");
        image.alt = "";
        image.src = new URL("assets/icon/icon.svg", assetBase).href;
        var wordmark = document.createElement("span");
        wordmark.textContent = "total-recall";
        banner.append(image, wordmark);
        content.prepend(banner);
        var style = document.createElement("style");
        style.textContent = [
            ".total-recall-banner{display:flex;align-items:center;gap:.65rem;margin:0 0 1.5rem;padding:.65rem 0;border-bottom:1px solid var(--table-border-color, #ddd);font-size:1.35rem;font-weight:500}",
            ".total-recall-banner img{width:2.1rem;height:2.1rem;object-fit:contain}",
            ":is(html.navy,html.coal,html.ayu) .total-recall-banner img{filter:invert(1) hue-rotate(180deg)}"
        ].join("");
        document.head.appendChild(style);
    }
    if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", installBanner);
    else installBanner();
})();
