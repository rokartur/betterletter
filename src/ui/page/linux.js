// The pointer lives in the window of the app here, and this is what it does to the page. Each answers what it is over now.
(() => {
    const own = globalThis.betterletter, root = document.documentElement;
    if (!own) return;
    let start = null, link = null;

    const inside = (x, y) => [Math.max(0, Math.min(x, innerWidth - 1)), Math.max(0, Math.min(y, innerHeight - 1))];
    const link_at = (x, y) => document.elementFromPoint(x, y)?.closest("a[href], area[href]");
    const answer = (x, y, follow = null) => {
        const over = document.elementFromPoint(x, y) ?? root;
        // `page.js` hears these as it would those of a real pointer.
        over.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
        if (link_at(x, y)) return JSON.stringify({ cursor: "link", follow });
        const text = document.caretRangeFromPoint(x, y)?.startContainer;
        const words = text?.nodeType === Node.TEXT_NODE && over.contains(text) && [...over.childNodes].includes(text);
        return JSON.stringify({ cursor: words ? "text" : "none", follow });
    };

    Object.assign(own, {
        move(x, y, held) {
            const end = held && start && document.caretRangeFromPoint(...inside(x, y));
            // A hand that trembles on a link still means the link.
            if (end && Math.hypot(x - start.x, y - start.y) > 3) {
                getSelection().setBaseAndExtent(start.node, start.offset, end.startContainer, end.startOffset);
            }
            return answer(x, y);
        },
        press(x, y, count) {
            const at = document.caretRangeFromPoint(x, y), chosen = getSelection();
            link = link_at(x, y);
            start = at && count === 1 ? { x, y, node: at.startContainer, offset: at.startOffset } : null;
            chosen.removeAllRanges();
            if (at && count > 1) {
                const unit = count === 2 ? "word" : "paragraphboundary";
                chosen.collapse(at.startContainer, at.startOffset);
                // From the end of the word: at its start, a step back would lead to the one before.
                chosen.modify("move", "forward", unit);
                chosen.modify("extend", "backward", unit);
            }
            return answer(x, y);
        },
        lift(x, y) {
            const same = link && link === link_at(x, y) && getSelection().isCollapsed;
            const follow = same ? link.href : null;
            start = link = null;
            return answer(x, y, follow);
        },
        leave() {
            root.dispatchEvent(new MouseEvent("mouseleave"));
            return JSON.stringify({ cursor: "none", follow: null });
        },
        slide(by) {
            document.scrollingElement.scrollBy(-by, 0);
            return JSON.stringify({ cursor: "none", follow: null });
        },
    });
})();
