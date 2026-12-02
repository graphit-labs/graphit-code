// Graphit Code site: mobile menu, copy buttons and the web UI tour tabs. The page works without it.

const menu = document.querySelector("#menu-toggle");
const nav = document.querySelector("#site-nav");
const closeMenu = () => {
  nav?.classList.remove("is-open");
  menu?.setAttribute("aria-expanded", "false");
};
menu?.addEventListener("click", () => {
  const open = nav?.classList.toggle("is-open");
  menu.setAttribute("aria-expanded", String(Boolean(open)));
});
nav?.querySelectorAll("a").forEach((link) => link.addEventListener("click", closeMenu));
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && nav?.classList.contains("is-open")) {
    closeMenu();
    menu?.focus();
  }
});

// Copy buttons: data-copy holds the text, or data-copy-target copies the block's <pre>.
document.querySelectorAll(".copy").forEach((button) => {
  const label = button.textContent;
  button.addEventListener("click", async () => {
    const text = button.dataset.copy ?? button.closest("[data-copy-root]")?.querySelector("pre")?.innerText ?? "";
    try {
      await navigator.clipboard.writeText(text.trim());
      button.textContent = "Copied";
      button.classList.add("is-done");
    } catch {
      button.textContent = "Select and copy";
    }
    setTimeout(() => {
      button.textContent = label;
      button.classList.remove("is-done");
    }, 1800);
  });
});

// Tabs (WAI-ARIA pattern): click, or arrow keys, Home and End.
document.querySelectorAll('[role="tablist"]').forEach((list) => {
  const tabs = [...list.querySelectorAll('[role="tab"]')];
  const select = (tab, focus) => {
    tabs.forEach((item) => {
      const on = item === tab;
      item.setAttribute("aria-selected", String(on));
      item.tabIndex = on ? 0 : -1;
      const panel = document.getElementById(item.getAttribute("aria-controls"));
      if (panel) panel.hidden = !on;
    });
    if (focus) tab.focus();
  };
  tabs.forEach((tab, index) => {
    tab.addEventListener("click", () => select(tab, false));
    tab.addEventListener("keydown", (event) => {
      const next = {
        ArrowRight: tabs[(index + 1) % tabs.length],
        ArrowDown: tabs[(index + 1) % tabs.length],
        ArrowLeft: tabs[(index - 1 + tabs.length) % tabs.length],
        ArrowUp: tabs[(index - 1 + tabs.length) % tabs.length],
        Home: tabs[0],
        End: tabs[tabs.length - 1],
      }[event.key];
      if (next) {
        event.preventDefault();
        select(next, true);
      }
    });
  });
});
