(() => {
    const root = document.documentElement, body = document.body, all = document.querySelector("betterletter-all");
    if (!all) return;
    const load = Number(root.dataset.load);
    const say = (said) => webkit.messageHandlers.page.postMessage(JSON.stringify({ load, ...said }));

    // A page with nothing behind its text stands on the card itself.
    const bare = (style) => style.backgroundImage === "none" && /^(transparent|rgba\(.*, 0\))$/.test(style.backgroundColor);
    if (bare(getComputedStyle(body)) && bare(getComputedStyle(root))) root.style.backgroundColor = root.dataset.card;

    // How much room it takes.
    const sum = (element, names) => names.reduce((sum, name) => sum + (parseFloat(getComputedStyle(element)[name]) || 0), 0);
    let told = "", width = innerWidth, height = innerHeight, asked = 0;
    const measure = (always) => {
        const under = sum(body, ["paddingBottom", "borderBottomWidth", "marginBottom"]) + sum(root, ["paddingBottom"]);
        // It asks for width once: `100vw` would ask for ever more, and rounding tells 631 and 632 in turns.
        if (!asked && root.scrollWidth > innerWidth + 1) asked = root.scrollWidth + sum(root, ["paddingRight"]);
        const said = { kind: "size", height: Math.ceil(all.getBoundingClientRect().bottom + scrollY + under), need: asked };
        // `100vh` in a page grows with the room it is given, which must not ask for more room.
        const ours = innerWidth === width && innerHeight !== height;
        [width, height] = [innerWidth, innerHeight];
        const now = JSON.stringify(said);
        if (now === told && !always) return;
        told = now;
        if (always || !ours) say(said);
    };
    new ResizeObserver(() => measure()).observe(all);
    addEventListener("resize", () => measure());
    // The observer rests while the page is out of sight; pictures arrive all the same.
    addEventListener("load", () => measure(true), true);
    // Without an address a picture shows its description, and not the sign of a broken one.
    addEventListener("error", (event) => event.target.removeAttribute?.("src"), true);
    measure(true);

    let over = null;
    const point = (link) => {
        if (link !== over) say({ kind: "link", address: (over = link) });
    };
    addEventListener("mouseover", (event) => point(event.target.closest?.("a[href], area[href]")?.href ?? null), true);
    root.addEventListener("mouseleave", () => point(null));

    let settles;
    document.addEventListener("selectionchange", () => {
        clearTimeout(settles);
        settles = setTimeout(() => say({ kind: "words", words: String(getSelection()) }), 60);
    });

    // Words are compared the way the app does it (`find::same`).
    const alike = { "ł": "l", "đ": "d", "ð": "d", "ø": "o", "ı": "i", "ŧ": "t", "ß": "ss", "æ": "ae", "œ": "oe", "…": "..." };
    const fold = (letter) => {
        if (/\s/.test(letter)) return " ";
        if (/[‘’‚′]/.test(letter)) return "'";
        if (/[“”„″«»]/.test(letter)) return '"';
        if (/[‐‑–—−]/.test(letter)) return "-";
        const lower = letter.normalize("NFD").replace(/[\p{M}\p{Cf}]/gu, "").toLowerCase();
        return alike[lower] ?? lower;
    };
    const letters = () => {
        const found = [], blocks = new Map();
        const block = (element) => {
            if (!blocks.has(element)) {
                const inline = element !== all && getComputedStyle(element).display === "inline";
                blocks.set(element, inline ? block(element.parentElement) : element);
            }
            return blocks.get(element);
        };
        const push = (letter, node, from, to) => {
            if (letter !== " " || found.at(-1)?.letter !== " ") found.push({ letter, node, from, to });
        };
        const walker = document.createTreeWalker(all, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
        let last = null;
        while (walker.nextNode()) {
            const node = walker.currentNode;
            if (node.nodeType === Node.ELEMENT_NODE) {
                if (node.localName === "br") push(" ", null, 0, 0);
                continue;
            }
            const own = node.parentElement;
            if (own.checkVisibility && !own.checkVisibility()) continue;
            if (block(own) !== last) found.push({ letter: "\n" });
            last = block(own);
            let at = 0;
            for (const letter of node.data) {
                for (const one of fold(letter)) push(one, node, at, at + letter.length);
                at += letter.length;
            }
        }
        return found;
    };
    let places = [];
    const mark = (name, ranges) => {
        if (!globalThis.Highlight) return;
        // WebKit leaves the old places painted when a new highlight takes the name of theirs.
        CSS.highlights.get(name)?.clear();
        CSS.highlights.set(name, new Highlight(...ranges));
    };
    globalThis.betterletter = {
        find(words) {
            const wanted = [...words].map(fold).join("").replace(/ +/g, " ");
            const all = wanted.trim() ? letters() : [];
            const text = all.map((one) => one.letter).join("");
            places = [];
            for (let at = text.indexOf(wanted); all.length && at >= 0; at = text.indexOf(wanted, at + wanted.length)) {
                const seen = all.slice(at, at + wanted.length).filter((one) => one.node);
                if (!seen.length) continue;
                const range = new Range();
                range.setStart(seen[0].node, seen[0].from);
                range.setEnd(seen.at(-1).node, seen.at(-1).to);
                places.push(range);
            }
            mark("betterletter-found", places);
            mark("betterletter-at", []);
        },
        at(number) {
            mark("betterletter-at", places.slice(number, number + 1));
        },
        seek(number) {
            const box = places[Math.min(number, places.length - 1)]?.getBoundingClientRect();
            say({ kind: "found", top: (box?.top ?? 0) + scrollY, bottom: (box?.bottom ?? 0) + scrollY });
        },
        unselect() {
            getSelection().removeAllRanges();
        },
    };
})();
