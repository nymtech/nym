"use client";

import { useEffect, useRef } from "react";
import Link from "next/link";

// Section icons as SVG path data on a 24 x 24 grid, drawn as strokes.
const ICONS = {
  specs: "M6 2h9l5 5v15H6z M15 2v5h5 M9 8h3 M9 12h8 M9 16h8",
  threat:
    "M12 2l8 3v6c0 5-3.5 9-8 11-4.5-2-8-6-8-11V5z M7.5 12s1.8-3 4.5-3 4.5 3 4.5 3-1.8 3-4.5 3-4.5-3-4.5-3z M12 12h.01",
  vpn: "M5 11h14v11H5z M8 11V7a4 4 0 0 1 8 0v4 M12 15v3",
  // An entry node, one layer of three mix nodes, and an exit node.
  network:
    "M3.9 12a0.9 0.9 0 1 1-1.8 0 0.9 0.9 0 1 1 1.8 0z M12.9 4a0.9 0.9 0 1 1-1.8 0 0.9 0.9 0 1 1 1.8 0z M12.9 12a0.9 0.9 0 1 1-1.8 0 0.9 0.9 0 1 1 1.8 0z M12.9 20a0.9 0.9 0 1 1-1.8 0 0.9 0.9 0 1 1 1.8 0z M21.9 12a0.9 0.9 0 1 1-1.8 0 0.9 0.9 0 1 1 1.8 0z M5.5 9.7L9.5 6.3 M6.4 12L8.6 12 M5.5 14.3L9.5 17.7 M14.5 6.3L18.5 9.7 M15.4 12L17.6 12 M14.5 17.7L18.5 14.3",
  developers: "M2 4h20v16H2z M2 8h20 M6 12l3 2.5L6 17 M12 17h6",
  operators:
    "M3 2h18v6H3z M3 9h18v6H3z M3 16h18v6H3z M6 5h.01 M6 12h.01 M6 19h.01 M10 5h8 M10 12h8 M10 19h8",
  apis: "M8 3C6 3 5 4 5 6v3c0 1.5-1 3-2.5 3 1.5 0 2.5 1.5 2.5 3v3c0 2 1 3 3 3 M16 3c2 0 3 1 3 3v3c0 1.5 1 3 2.5 3-1.5 0-2.5 1.5-2.5 3v3c0 2-1 3-3 3 M9 12h.01 M12 12h.01 M15 12h.01",
  about: "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0z M12 11v6 M12 7.5h.01",
} satisfies Record<string, string>;

// Each field pixel is a whole number of device pixels, so all pixels are equal squares.
const PIXEL_CSS = 1.5;
const ICON_FILL = 0.8;
const ICON_MAX_CSS = 112;
const PERIOD_MS = { min: 18000, max: 30000 };
const FRAME_MS = 45;
// Smallest field, in pixels, worth drawing an icon in.
const MIN_FIELD = 8;
// A rasterised icon pixel counts as filled above this alpha.
const ICON_ALPHA_MIN = 110;
// Cycle phases, as fractions of the cycle: noise only until GATHER, gathering
// until HOLD, holding until SCATTER, then scattering until the end.
const PHASE = { gather: 0.1, hold: 0.5, scatter: 0.65 };
// The still frame for reduced motion sits in the hold phase.
const STILL_PHASE = 0.6;

type Rgb = [number, number, number];

type Swarm = {
  w: number;
  h: number;
  image: ImageData;
  // Each particle has a home pixel in the icon and a free position in the noise.
  homeX: Int16Array;
  homeY: Int16Array;
  freeX: Float32Array;
  freeY: Float32Array;
  delay: Float32Array;
};

// Draws the icon at its pixel size and returns one particle per filled pixel,
// or null when the browser gives no 2D context.
const makeSwarm = (
  ctx: CanvasRenderingContext2D,
  icon: string,
  w: number,
  h: number,
  iconMax: number,
): Swarm | null => {
  const size = Math.max(MIN_FIELD, Math.min(Math.floor(Math.min(w, h) * ICON_FILL), iconMax));
  const off = document.createElement("canvas");
  off.width = off.height = size;
  const offCtx = off.getContext("2d");
  if (!offCtx) return null;
  offCtx.scale(size / 24, size / 24);
  offCtx.lineWidth = 1.6;
  offCtx.lineCap = "round";
  offCtx.lineJoin = "round";
  offCtx.stroke(new Path2D(icon));
  const alpha = offCtx.getImageData(0, 0, size, size).data;
  const dx = Math.floor((w - size) / 2);
  const dy = Math.floor((h - size) / 2);
  const homes: number[] = [];
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      if (alpha[(y * size + x) * 4 + 3] > ICON_ALPHA_MIN) homes.push(dx + x, dy + y);
    }
  }
  const n = homes.length / 2;
  const swarm: Swarm = {
    w,
    h,
    image: ctx.createImageData(w, h),
    homeX: new Int16Array(n),
    homeY: new Int16Array(n),
    freeX: new Float32Array(n),
    freeY: new Float32Array(n),
    delay: new Float32Array(n),
  };
  for (let i = 0; i < n; i++) {
    swarm.homeX[i] = homes[2 * i];
    swarm.homeY[i] = homes[2 * i + 1];
    swarm.freeX[i] = Math.random() * w;
    swarm.freeY[i] = Math.random() * h;
    swarm.delay[i] = Math.random();
  }
  return swarm;
};

// Canvas normalises any opaque CSS colour to "#rrggbb" when assigned to fillStyle.
const primaryColour = (ctx: CanvasRenderingContext2D, el: Element): Rgb => {
  ctx.fillStyle = getComputedStyle(el).getPropertyValue("--colorPrimary").trim();
  const hex = String(ctx.fillStyle);
  return [parseInt(hex.slice(1, 3), 16), parseInt(hex.slice(3, 5), 16), parseInt(hex.slice(5, 7), 16)];
};

const smooth = (v: number) => v * v * (3 - 2 * v);

// p is the position in the cycle, 0 to 1 (see PHASE).
const drawSwarm = (ctx: CanvasRenderingContext2D, s: Swarm, colour: Rgb, p: number) => {
  const gather =
    p < PHASE.gather
      ? 0
      : p < PHASE.hold
        ? (p - PHASE.gather) / (PHASE.hold - PHASE.gather)
        : p < PHASE.scatter
          ? 1
          : 1 - (p - PHASE.scatter) / (1 - PHASE.scatter);
  const px = s.image.data;
  px.fill(0);
  const put = (x: number, y: number, alpha: number) => {
    if (x < 0 || y < 0 || x >= s.w || y >= s.h) return;
    const i = (y * s.w + x) * 4;
    if (alpha <= px[i + 3]) return;
    px[i] = colour[0];
    px[i + 1] = colour[1];
    px[i + 2] = colour[2];
    px[i + 3] = alpha;
  };
  // Background noise thins out while the icon holds, so the icon stands out.
  const density = 0.12 * (1 - 0.75 * gather);
  const count = Math.round(density * s.w * s.h);
  for (let i = 0; i < count; i++) {
    put(Math.floor(Math.random() * s.w), Math.floor(Math.random() * s.h), 90);
  }
  for (let i = 0; i < s.homeX.length; i++) {
    // Free positions take a random step each frame, held inside the field.
    s.freeX[i] = Math.min(s.w - 1, Math.max(0, s.freeX[i] + Math.random() * 2 - 1));
    s.freeY[i] = Math.min(s.h - 1, Math.max(0, s.freeY[i] + Math.random() * 2 - 1));
    // Each particle moves in its own window of the gather, so the icon builds up.
    const k = smooth(Math.min(1, Math.max(0, (gather - s.delay[i] * 0.5) / 0.5)));
    const x = Math.round(s.freeX[i] + (s.homeX[i] - s.freeX[i]) * k);
    const y = Math.round(s.freeY[i] + (s.homeY[i] - s.freeY[i]) * k);
    put(x, y, 115 + 140 * k);
  }
  ctx.putImageData(s.image, 0, 0);
};

const IconArt = ({ icon }: { icon: string }) => {
  const ref = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const canvas = ref.current;
    const box = canvas?.parentElement;
    const ctx = canvas?.getContext("2d");
    if (!canvas || !box || !ctx) return;
    const motion = window.matchMedia("(prefers-reduced-motion: reduce)");
    let swarm: Swarm | null = null;
    let colour = primaryColour(ctx, canvas);
    let sizeKey = "";
    let visible = true;
    let frame = 0;

    const draw = (p: number) => {
      if (swarm) drawSwarm(ctx, swarm, colour, p);
    };
    // With reduced motion there is no loop, so each change draws the still frame.
    const drawIfStill = () => {
      if (motion.matches) draw(STILL_PHASE);
    };

    // Size the field to the box in whole device pixels. Zoom changes the device
    // pixel ratio, so the key includes it as well as the field size.
    const fit = () => {
      const dpr = window.devicePixelRatio || 1;
      const cell = Math.max(1, Math.round(PIXEL_CSS * dpr));
      const w = Math.floor((box.clientWidth * dpr) / cell);
      const h = Math.floor((box.clientHeight * dpr) / cell);
      const key = `${w}x${h}@${dpr}`;
      if (w < MIN_FIELD || h < MIN_FIELD || key === sizeKey) return;
      sizeKey = key;
      canvas.width = w;
      canvas.height = h;
      canvas.style.width = `${(w * cell) / dpr}px`;
      canvas.style.height = `${(h * cell) / dpr}px`;
      swarm = makeSwarm(ctx, icon, w, h, Math.floor((ICON_MAX_CSS * dpr) / cell));
      drawIfStill();
    };

    // A move to a screen with another pixel ratio does not resize the box, so
    // watch the ratio itself. The query matches one ratio, so renew it on change.
    let dprQuery: MediaQueryList | null = null;
    const watchDpr = () => {
      dprQuery?.removeEventListener("change", onDprChange);
      dprQuery = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
      dprQuery.addEventListener("change", onDprChange);
    };
    function onDprChange() {
      fit();
      watchDpr();
    }

    // Each cycle gets a new random length, and the first starts at a random point,
    // so the cards drift apart and never settle into a pattern.
    const randomPeriod = () => PERIOD_MS.min + Math.random() * (PERIOD_MS.max - PERIOD_MS.min);
    let period = randomPeriod();
    let cycleStart = performance.now() - Math.random() * period;
    let last = 0;
    const loop = (t: number) => {
      if (t - last >= FRAME_MS) {
        last = t;
        while (t - cycleStart >= period) {
          cycleStart += period;
          period = randomPeriod();
        }
        draw(Math.max(0, (t - cycleStart) / period));
      }
      frame = requestAnimationFrame(loop);
    };
    // Run the loop only while the card is on screen and motion is allowed.
    const sync = () => {
      const run = visible && !motion.matches;
      if (run && !frame) frame = requestAnimationFrame(loop);
      if (!run && frame) {
        cancelAnimationFrame(frame);
        frame = 0;
      }
      drawIfStill();
    };

    const resize = new ResizeObserver(fit);
    const onScreen = new IntersectionObserver(([entry]) => {
      visible = entry.isIntersecting;
      sync();
    });
    const theme = new MutationObserver(() => {
      colour = primaryColour(ctx, canvas);
      drawIfStill();
    });

    fit();
    watchDpr();
    resize.observe(box);
    onScreen.observe(box);
    theme.observe(document.documentElement, { attributes: true, attributeFilter: ["class", "style"] });
    motion.addEventListener("change", sync);
    sync();

    return () => {
      cancelAnimationFrame(frame);
      resize.disconnect();
      onScreen.disconnect();
      theme.disconnect();
      motion.removeEventListener("change", sync);
      dprQuery?.removeEventListener("change", onDprChange);
    };
  }, [icon]);

  return (
    <div className="landing-art" aria-hidden="true">
      <canvas ref={ref} />
    </div>
  );
};

// Same order as the top bar (content/_meta.js).
const sections = [
  {
    title: "Specs",
    description: "Specifications for the protocols and components of the network.",
    href: "/specifications",
    icon: ICONS.specs,
  },
  {
    title: "Threat Model",
    description: "Threat actors, linkage vectors, and the defences against them.",
    href: "/threat-model",
    icon: ICONS.threat,
  },
  {
    title: "NymVPN",
    description: "How NymVPN uses the network, its CLI, and its threat analysis.",
    href: "/nymvpn",
    icon: ICONS.vpn,
  },
  {
    title: "Network",
    description: "Architecture, cryptography, and how the Mixnet protects your traffic.",
    href: "/network",
    icon: ICONS.network,
  },
  {
    title: "Developers",
    description: "SDKs, tutorials, and integration guides for building on Nym.",
    href: "/developers",
    icon: ICONS.developers,
  },
  {
    title: "Operators",
    description: "Set up and maintain Nym nodes and network infrastructure.",
    href: "/operators/introduction",
    icon: ICONS.operators,
  },
  {
    title: "APIs",
    description: "Interactive references for querying Nym infrastructure.",
    href: "/apis/introduction",
    icon: ICONS.apis,
  },
  {
    title: "About",
    description: "How these docs are checked, and how to use them with AI tools.",
    href: "/about/how-these-docs-are-checked",
    icon: ICONS.about,
  },
];

const libraryGroups = [
  {
    label: "Transport · Rust",
    items: [
      {
        name: "nym-sdk",
        runtime: "native",
        description:
          "Async Mixnet client with AsyncRead/AsyncWrite streams.",
        href: "/developers/rust",
      },
      {
        name: "nym-smolmix",
        runtime: "native",
        description:
          "TCP/UDP tunnel over the Mixnet on a userspace smoltcp stack.",
        href: "/developers/smolmix",
      },
      {
        name: "nym-smoldvpn",
        runtime: "native",
        description:
          "WireGuard dVPN for throughput-bound work. No Mixnet timing protection.",
        href: "/developers/smoldvpn",
      },
    ],
  },
  {
    label: "Transport · TypeScript",
    items: [
      {
        name: "mix-fetch",
        runtime: "browser/WebView · Node.js",
        description:
          "fetch()-compatible HTTP(S) requests through the Mixnet.",
        href: "/developers/mix-fetch",
      },
      {
        name: "mix-tunnel",
        runtime: "browser/WebView · Node.js",
        description:
          "The shared tunnel that mix-fetch, mix-dns and mix-websocket ride on.",
        href: "/developers/mix-tunnel",
      },
      {
        name: "mix-dns",
        runtime: "browser/WebView · Node.js",
        description: "DNS-over-HTTPS lookups through the Mixnet.",
        href: "/developers/mix-dns",
      },
      {
        name: "mix-websocket",
        runtime: "browser/WebView · Node.js",
        description: "ws and wss connections through the Mixnet.",
        href: "/developers/mix-websocket",
      },
      {
        name: "TypeScript SDK",
        runtime: "browser/WebView",
        description:
          "Raw Mixnet messaging via WebSocket, plus Nyx smart contract bindings.",
        href: "/developers/typescript",
      },
    ],
  },
  {
    label: "Hygiene · Rust",
    items: [
      {
        name: "nym-swizzle",
        description:
          "Shapes request timing and content so the destination learns less.",
        href: "/developers/swizzle",
      },
      {
        name: "nym-swizzle-zcash",
        description:
          "The same primitives as finished Zcash light-client policy.",
        href: "/developers/swizzle/zcash",
      },
    ],
  },
];

type Library = { name: string; runtime?: string; description: string; href: string };

const LibraryLink = ({ item }: { item: Library }) => (
  <Link href={item.href} className="landing-lib" title={item.description}>
    <span className="landing-lib-name">{item.name}</span>
    {item.runtime && <span className="landing-lib-runtime">{item.runtime}</span>}
    <span className="landing-sr-only">{item.description}</span>
  </Link>
);

const FooterLinks = () => (
  <span className="landing-footer-links">
    <a href="https://github.com/nymtech" target="_blank" rel="noopener noreferrer">
      GitHub
    </a>
    <a href="https://matrix.to/#/#operators:nymtech.chat" target="_blank" rel="noopener noreferrer">
      Matrix
    </a>
    <a href="https://nym.com" target="_blank" rel="noopener noreferrer">
      nym.com
    </a>
  </span>
);

const SectionGrid = () => (
  <div className="landing-grid">
    {sections.map((s) => (
      <Link key={s.href} href={s.href} className="landing-cell">
        <div className="landing-card">
          <div className="landing-card-title">
            <h2 className="landing-heading">{s.title}</h2>
            <span aria-hidden="true">&rsaquo;</span>
          </div>
          <p className="landing-card-desc">{s.description}</p>
          <IconArt icon={s.icon} />
        </div>
      </Link>
    ))}
  </div>
);

export const LandingPage = () => (
  <div className="landing">
    <h1 className="landing-sr-only">Nym documentation</h1>
    <SectionGrid />
    <aside className="landing-side">
      <h2 className="landing-heading">Libraries</h2>
      {libraryGroups.map((group) => (
        <div key={group.label}>
          <div className="landing-group-label">{group.label}</div>
          {group.items.map((item) => (
            <LibraryLink key={item.name} item={item} />
          ))}
        </div>
      ))}
      <FooterLinks />
    </aside>
  </div>
);
