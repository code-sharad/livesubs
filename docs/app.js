(() => {
  "use strict";

  /* Header state and section scrollspy */

  const header = document.getElementById("site-header");
  const navLinks = Array.from(document.querySelectorAll('.nav-pill a[href^="#"], .mobile-menu a[href^="#"]'));
  const sections = Array.from(document.querySelectorAll("main section[id]"));

  if (header) {
    let ticking = false;

    const updateHeader = () => {
      ticking = false;
      header.classList.toggle("is-scrolled", window.scrollY > 8);

      const probe = window.scrollY + 150;
      let current = null;
      sections.forEach((section) => {
        if (section.offsetTop <= probe) current = `#${section.id}`;
      });

      navLinks.forEach((link) => {
        if (link.getAttribute("href") === current) {
          link.setAttribute("aria-current", "location");
        } else {
          link.removeAttribute("aria-current");
        }
      });
    };

    const requestUpdate = () => {
      if (!ticking) {
        ticking = true;
        window.requestAnimationFrame(updateHeader);
      }
    };

    window.addEventListener("scroll", requestUpdate, { passive: true });
    window.addEventListener("resize", requestUpdate);
    window.addEventListener("load", updateHeader);
    updateHeader();
  }

  /* Mobile menu */

  const menuToggle = document.querySelector(".menu-toggle");
  const mobileMenu = document.getElementById("mobile-menu");

  if (menuToggle && mobileMenu) {
    const setMenu = (open) => {
      menuToggle.setAttribute("aria-expanded", String(open));
      menuToggle.setAttribute("aria-label", open ? "Close menu" : "Open menu");
      mobileMenu.hidden = !open;
    };

    menuToggle.addEventListener("click", () => {
      setMenu(menuToggle.getAttribute("aria-expanded") !== "true");
    });

    mobileMenu.querySelectorAll("a").forEach((link) => {
      link.addEventListener("click", () => setMenu(false));
    });

    document.addEventListener("keydown", (event) => {
      if (event.key === "Escape" && menuToggle.getAttribute("aria-expanded") === "true") {
        setMenu(false);
        menuToggle.focus();
      }
    });

    window.addEventListener("resize", () => {
      if (window.innerWidth > 940 && menuToggle.getAttribute("aria-expanded") === "true") {
        setMenu(false);
      }
    });
  }

  /* Caption elision: keep the newest words visible, drop older words at the left. */

  const fitCaption = (element) => {
    const full = element.dataset.full;
    if (!full) return;

    element.textContent = full;
    if (element.scrollWidth <= element.clientWidth + 0.5) return;

    const words = full.split(/\s+/);
    let low = 1;
    let high = words.length;

    while (low < high) {
      const mid = Math.ceil((low + high) / 2);
      element.textContent = "\u2026" + words.slice(words.length - mid).join(" ");
      if (element.scrollWidth <= element.clientWidth + 0.5) {
        low = mid;
      } else {
        high = mid - 1;
      }
    }

    element.textContent = "\u2026" + words.slice(words.length - low).join(" ");
  };

  const strips = document.querySelectorAll(".caption-strip");

  strips.forEach((strip) => {
    const caption = strip.querySelector(".caption-text[data-full]");
    if (caption) fitCaption(caption);
  });

  if ("ResizeObserver" in window) {
    const observer = new ResizeObserver((entries) => {
      entries.forEach((entry) => {
        const caption = entry.target.querySelector(".caption-text[data-full]");
        if (caption) fitCaption(caption);
      });
    });
    strips.forEach((strip) => observer.observe(strip));
  } else {
    window.addEventListener("resize", () => {
      strips.forEach((strip) => {
        const caption = strip.querySelector(".caption-text[data-full]");
        if (caption) fitCaption(caption);
      });
    });
  }

  if (document.fonts && document.fonts.ready) {
    document.fonts.ready.then(() => {
      strips.forEach((strip) => {
        const caption = strip.querySelector(".caption-text[data-full]");
        if (caption) fitCaption(caption);
      });
    });
  }

  /* Subtitle size preview */

  const sizeRange = document.getElementById("size-range");
  const sizeValue = document.getElementById("size-value");
  const demoStrip = document.querySelector(".demo-strip");

  if (sizeRange && sizeValue && demoStrip) {
    const demoCaption = demoStrip.querySelector(".caption-text[data-full]");

    const updateSize = () => {
      const size = Number(sizeRange.value);
      sizeValue.textContent = `${size} px`;
      sizeRange.setAttribute("aria-valuetext", `${size} pixels`);
      demoStrip.style.setProperty("--demo-size", `${size}px`);
      if (demoCaption) fitCaption(demoCaption);
    };

    sizeRange.addEventListener("input", updateSize);
    updateSize();
  }

  /* Privacy data path */

  const pathForm = document.getElementById("path-form");

  if (pathForm) {
    const audioIcon = document.getElementById("audio-icon");
    const audioDest = document.getElementById("audio-dest");
    const textIcon = document.getElementById("text-icon");
    const textDest = document.getElementById("text-dest");
    const appNotice = document.getElementById("app-notice");
    const pathStatus = document.getElementById("path-status");

    const audioPaths = {
      local: { icon: "#i-monitor", text: "Stays on this computer" },
      fish: { icon: "#i-cloud", text: "Streams to Fish Audio" },
    };

    const textPaths = {
      none: { icon: "#i-minus", text: "Not translated" },
      google: { icon: "#i-globe", text: "Sent to Google Translate" },
      local: { icon: "#i-monitor", text: "Translated locally with Argos" },
    };

    const notices = {
      "local:none": "Audio and text stay on this device.",
      "local:google": "Audio stays on this device. Google translates the text into English.",
      "local:local": "Offline Japanese to English requires the Argos model.",
      "fish:none": "System audio goes to Fish Audio. An API key is required.",
      "fish:google":
        "Fish Audio receives system audio and detects the language. Google translates the text.",
      "fish:local": "System audio goes to Fish Audio. An API key is required.",
    };

    const updatePath = (announce) => {
      const stt = pathForm.querySelector('input[name="stt"]:checked').value;
      const translator = pathForm.querySelector('input[name="translator"]:checked').value;
      const audio = audioPaths[stt];
      const text = textPaths[translator];
      const key = `${stt}:${translator}`;

      audioIcon.setAttribute("href", audio.icon);
      audioDest.textContent = audio.text;
      textIcon.setAttribute("href", text.icon);
      textDest.textContent = text.text;
      appNotice.textContent = notices[key];

      if (announce) {
        pathStatus.textContent = `Audio: ${audio.text}. Text: ${text.text}.`;
      }
    };

    pathForm.addEventListener("change", () => updatePath(true));
    updatePath(false);
  }

  /* Setup tabs */

  document.querySelectorAll('[role="tablist"]').forEach((tablist) => {
    const tabs = Array.from(tablist.querySelectorAll('[role="tab"]'));

    const selectTab = (index, focus = false) => {
      tabs.forEach((tab, i) => {
        const selected = i === index;
        tab.setAttribute("aria-selected", String(selected));
        tab.tabIndex = selected ? 0 : -1;
        const panel = document.getElementById(tab.getAttribute("aria-controls"));
        if (panel) panel.hidden = !selected;
      });
      if (focus) tabs[index].focus();
    };

    tabs.forEach((tab, index) => {
      tab.addEventListener("click", () => selectTab(index));
      tab.addEventListener("keydown", (event) => {
        let next;
        if (event.key === "ArrowRight" || event.key === "ArrowDown") {
          next = (index + 1) % tabs.length;
        } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
          next = (index - 1 + tabs.length) % tabs.length;
        } else if (event.key === "Home") {
          next = 0;
        } else if (event.key === "End") {
          next = tabs.length - 1;
        } else {
          return;
        }
        event.preventDefault();
        selectTab(next, true);
      });
    });
  });

  /* Copy buttons */

  const copyText = async (text) => {
    if (navigator.clipboard && window.isSecureContext) {
      try {
        await navigator.clipboard.writeText(text);
        return;
      } catch {
        /* fall through to the selection fallback */
      }
    }

    const area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.top = "-1000px";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    let copied = false;
    try {
      copied = document.execCommand("copy");
    } catch {
      copied = false;
    }
    area.remove();
    if (!copied) throw new Error("Copy failed");
  };

  document.querySelectorAll("[data-copy-target]").forEach((button) => {
    const target = document.getElementById(button.dataset.copyTarget);
    if (!target) return;

    const label = button.querySelector(".copy-label");
    const originalLabel = label ? label.textContent : button.getAttribute("aria-label");
    let resetTimer;

    button.addEventListener("click", async () => {
      const text = target.textContent.trim();
      window.clearTimeout(resetTimer);

      try {
        await copyText(text);
        button.classList.add("is-copied");
        if (label) {
          label.textContent = "Copied";
        } else {
          button.setAttribute("aria-label", "Copied");
        }
      } catch {
        button.classList.remove("is-copied");
        if (label) {
          label.textContent = "Copy failed";
        } else {
          button.setAttribute("aria-label", "Copy failed");
        }
      }

      resetTimer = window.setTimeout(() => {
        button.classList.remove("is-copied");
        if (label) {
          label.textContent = originalLabel;
        } else {
          button.setAttribute("aria-label", originalLabel);
        }
      }, 1600);
    });
  });
})();
