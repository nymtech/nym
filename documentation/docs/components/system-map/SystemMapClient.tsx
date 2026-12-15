"use client";

import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  AREAS,
  AREA_LABELS,
  OPERATORS,
  OPERATOR_LABELS,
  type Area,
  type Operator,
  type Block,
} from "lib/system-map/types";

// Connector colours, assigned per consumer in canonical order.
const CONSUMER_COLOURS = ["#8b5cf6", "#ec4899", "#0ea5e9", "#f59e0b"];

// Text match on title, description, operator and area, all case-insensitive.
function matches(block: Block, q: string): boolean {
  if (!q) return true;
  const opLabel = block.operator ? OPERATOR_LABELS[block.operator] : "";
  const areaLabel =
    block.area === "consumers" ? "consumers" : AREA_LABELS[block.area];
  return [
    block.title,
    block.description ?? "",
    block.operator ?? "",
    opLabel,
    block.area,
    areaLabel,
  ]
    .join(" ")
    .toLowerCase()
    .includes(q);
}

function BlockCard({
  block,
  expanded,
  onToggle,
  rootRef,
}: {
  block: Block;
  expanded: boolean;
  onToggle: (id: string) => void;
  rootRef?: (el: HTMLDivElement | null) => void;
}) {
  return (
    <div className="system-map-block" ref={rootRef}>
      <button
        type="button"
        className="system-map-block-head"
        aria-expanded={expanded}
        onClick={() => onToggle(block.id)}
      >
        <span className="system-map-block-marker" aria-hidden="true">
          {expanded ? "−" : "+"}
        </span>
        <span className="system-map-block-text">
          <span className="system-map-block-titlerow">
            <span className="system-map-block-title">{block.title}</span>
            {block.operator && (
              <span className="system-map-op-tag">
                {OPERATOR_LABELS[block.operator]}
              </span>
            )}
          </span>
          {block.description && (
            <span className="system-map-block-desc">{block.description}</span>
          )}
        </span>
      </button>
      {expanded && (
        <div className="system-map-block-body">
          {block.body}
        </div>
      )}
    </div>
  );
}

interface Connector {
  key: string;
  d: string;
  colour: string;
}

export default function SystemMapClient({
  blocks,
  groups,
}: {
  blocks: Block[];
  groups: Record<Operator, ReactNode>;
}) {
  const [query, setQuery] = useState("");
  const [expanded, setExpanded] = useState<Set<string>>(new Set());
  const [collapsedAreas, setCollapsedAreas] = useState<Set<Area>>(new Set());
  const [collapsedOperators, setCollapsedOperators] = useState<Set<Operator>>(
    new Set(),
  );
  const [fullscreen, setFullscreen] = useState(false);
  const [isDesktop, setIsDesktop] = useState(false);
  const [connectors, setConnectors] = useState<Connector[]>([]);

  const rootRef = useRef<HTMLDivElement | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const consumerRefs = useRef<Map<string, HTMLElement>>(new Map());
  const rowheadRefs = useRef<Map<Operator, HTMLElement>>(new Map());

  const q = query.trim().toLowerCase();

  const toggle = (id: string) =>
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const toggleArea = (area: Area) =>
    setCollapsedAreas((prev) => {
      const next = new Set(prev);
      if (next.has(area)) next.delete(area);
      else next.add(area);
      return next;
    });

  const toggleOperator = (op: Operator) =>
    setCollapsedOperators((prev) => {
      const next = new Set(prev);
      if (next.has(op)) next.delete(op);
      else next.add(op);
      return next;
    });

  const filtered = useMemo(() => blocks.filter((b) => matches(b, q)), [blocks, q]);

  // Memoised so their identity is stable between renders (only changing when the
  // filter changes). recompute depends on `consumers`, so an unstable identity
  // would loop setConnectors -> render -> recompute -> setConnectors.
  const consumers = useMemo(
    () => filtered.filter((b) => b.area === "consumers"),
    [filtered],
  );
  const matrix = useMemo(
    () => filtered.filter((b) => b.area !== "consumers"),
    [filtered],
  );

  // Stable colour per consumer, keyed on canonical order so filtering never
  // shifts a consumer's colour.
  const consumerColour = useMemo(() => {
    const order = blocks.filter((b) => b.area === "consumers");
    const map = new Map<string, string>();
    order.forEach((b, i) =>
      map.set(b.id, CONSUMER_COLOURS[i % CONSUMER_COLOURS.length]),
    );
    return map;
  }, [blocks]);

  const presentOperators = useMemo(
    () =>
      OPERATORS.filter((op) =>
        blocks.some((b) => b.area !== "consumers" && b.operator === op),
      ),
    [blocks],
  );
  const rowOf = (op: Operator) => presentOperators.indexOf(op) + 2;
  const colOf = (area: Area) => AREAS.indexOf(area) + 2;

  const cellBlocks = (op: Operator, area: Area) =>
    matrix.filter((b) => b.operator === op && b.area === area);

  // Track desktop vs mobile so connectors are drawn only for the grid layout.
  useEffect(() => {
    const mq = window.matchMedia("(min-width: 1024px)");
    const update = () => setIsDesktop(mq.matches);
    update();
    mq.addEventListener("change", update);
    return () => mq.removeEventListener("change", update);
  }, []);

  // Measure consumer boxes and swimlane headers, then build connector paths in
  // the stage's coordinate space. Recomputed whenever layout can shift.
  const recompute = useCallback(() => {
    const stage = stageRef.current;
    if (!stage || !isDesktop) {
      setConnectors([]);
      return;
    }
    const sRect = stage.getBoundingClientRect();
    const paths: Connector[] = [];
    for (const consumer of consumers) {
      const cEl = consumerRefs.current.get(consumer.id);
      if (!cEl) continue;
      const cRect = cEl.getBoundingClientRect();
      const x1 = cRect.right - sRect.left;
      const y1 = cRect.top + cRect.height / 2 - sRect.top;
      for (const op of consumer.connects) {
        const rEl = rowheadRefs.current.get(op);
        if (!rEl) continue;
        const rRect = rEl.getBoundingClientRect();
        const x2 = rRect.left - sRect.left;
        const y2 = rRect.top + rRect.height / 2 - sRect.top;
        const dx = Math.max(24, (x2 - x1) / 2);
        paths.push({
          key: `${consumer.id}-${op}`,
          d: `M${x1},${y1} C${x1 + dx},${y1} ${x2 - dx},${y2} ${x2},${y2}`,
          colour: consumerColour.get(consumer.id) ?? CONSUMER_COLOURS[0],
        });
      }
    }
    setConnectors(paths);
  }, [consumers, consumerColour, isDesktop]);

  useEffect(() => {
    const raf = requestAnimationFrame(recompute);
    return () => cancelAnimationFrame(raf);
    // Redraw when anything that moves a box changes.
  }, [recompute, expanded, collapsedAreas, collapsedOperators, fullscreen]);

  useEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;
    const ro = new ResizeObserver(() => recompute());
    ro.observe(stage);
    return () => ro.disconnect();
  }, [recompute]);

  // Fullscreen acts as a modal dialog: Escape closes it, and Tab cycles through
  // the map's own controls so focus cannot reach the page hidden behind it.
  useEffect(() => {
    if (!fullscreen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") return setFullscreen(false);
      const root = rootRef.current;
      if (e.key !== "Tab" || !root) return;
      const items = root.querySelectorAll<HTMLElement>("button, input, a[href]");
      const first = items[0];
      const last = items[items.length - 1];
      if (e.shiftKey && document.activeElement === first) {
        e.preventDefault();
        last.focus();
      } else if (!e.shiftKey && document.activeElement === last) {
        e.preventDefault();
        first.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [fullscreen]);

  const isEmpty = consumers.length === 0 && matrix.length === 0;

  const setConsumerRef = (id: string) => (el: HTMLDivElement | null) => {
    if (el) consumerRefs.current.set(id, el);
    else consumerRefs.current.delete(id);
  };
  const setRowheadRef = (op: Operator) => (el: HTMLDivElement | null) => {
    if (el) rowheadRefs.current.set(op, el);
    else rowheadRefs.current.delete(op);
  };

  return (
    <div
      ref={rootRef}
      className={`nym-system-map${fullscreen ? " fullscreen" : ""}`}
      role={fullscreen ? "dialog" : undefined}
      aria-modal={fullscreen || undefined}
      aria-label={fullscreen ? "System map" : undefined}
    >
      <div className="system-map-controls">
        <input
          type="search"
          className="system-map-search"
          placeholder={"Filter blocks…"}
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          aria-label="Filter system-map blocks"
        />
        <button
          type="button"
          className="system-map-fullscreen-toggle"
          onClick={() => setFullscreen((v) => !v)}
        >
          {fullscreen ? "Exit fullscreen" : "View fullscreen"}
        </button>
      </div>
      <p className="system-map-hint">
        Select a block to show its details. Select a row title to hide or show that row.
      </p>

      {isEmpty ? (
        <p className="system-map-empty">
          No blocks match {"“"}
          {query}
          {"”"}.
        </p>
      ) : (
        <div className="system-map-scroll">
          <div className="system-map-stage" ref={stageRef}>
            <svg className="system-map-connectors" aria-hidden="true">
              {connectors.map((c) => (
                <path
                  key={c.key}
                  d={c.d}
                  fill="none"
                  stroke={c.colour}
                  strokeWidth={2}
                  strokeLinecap="round"
                />
              ))}
            </svg>

            <div className="system-map-body">
              {consumers.length > 0 && (
                <aside className="system-map-rail" aria-label="Consumers">
                  <div className="system-map-rail-title">Consumers</div>
                  {consumers.map((block) => (
                    <BlockCard
                      key={block.id}
                      block={block}
                      expanded={expanded.has(block.id)}
                      onToggle={toggle}
                      rootRef={setConsumerRef(block.id)}
                    />
                  ))}
                </aside>
              )}

              <div className="system-map-matrix">
                <div className="system-map-corner" aria-hidden="true" />
                {AREAS.map((area) => (
                  <div
                    key={`col-${area}`}
                    className="system-map-colhead"
                    style={{ gridColumn: colOf(area), gridRow: 1 }}
                  >
                    {AREA_LABELS[area]}
                  </div>
                ))}
                {/* Swimlane boxes bound each operator row, spanning every column
                    behind the header and cells. */}
                {presentOperators.map((op) => (
                  <div
                    key={`lane-${op}`}
                    className="system-map-swimlane"
                    style={{ gridColumn: "1 / -1", gridRow: rowOf(op) }}
                    aria-hidden="true"
                  />
                ))}
                {presentOperators.map((op) => {
                  const collapsed = collapsedOperators.has(op);
                  return (
                    <div
                      key={`row-${op}`}
                      className="system-map-rowhead"
                      data-collapsed={collapsed}
                      style={{ gridColumn: 1, gridRow: rowOf(op) }}
                      ref={setRowheadRef(op)}
                    >
                      <button
                        type="button"
                        className="system-map-swimlane-toggle"
                        aria-expanded={!collapsed}
                        onClick={() => toggleOperator(op)}
                      >
                        <span className="system-map-block-marker" aria-hidden="true">
                          {collapsed ? "+" : "−"}
                        </span>
                        <span className="system-map-rowhead-title">
                          {OPERATOR_LABELS[op]}
                        </span>
                      </button>
                      <div className="system-map-rowhead-desc">{groups[op]}</div>
                    </div>
                  );
                })}

                {AREAS.map((area) => {
                  const areaBlocks = matrix.filter((b) => b.area === area);
                  if (areaBlocks.length === 0) return null;
                  const collapsed = collapsedAreas.has(area);
                  return (
                    <section
                      key={`area-${area}`}
                      className="system-map-area"
                      data-collapsed={collapsed}
                    >
                      <button
                        type="button"
                        className="system-map-area-head"
                        aria-expanded={!collapsed}
                        onClick={() => toggleArea(area)}
                      >
                        <span className="system-map-block-marker" aria-hidden="true">
                          {collapsed ? "+" : "−"}
                        </span>
                        {AREA_LABELS[area]}
                        <span className="system-map-area-count">
                          {areaBlocks.length}
                        </span>
                      </button>
                      {presentOperators.map((op) => {
                        const cblocks = cellBlocks(op, area);
                        if (cblocks.length === 0) return null;
                        return (
                          <div
                            key={`cell-${op}-${area}`}
                            className={`system-map-cell${
                              collapsedOperators.has(op) ? " is-collapsed" : ""
                            }`}
                            style={{ gridColumn: colOf(area), gridRow: rowOf(op) }}
                          >
                            {cblocks.map((block) => (
                              <BlockCard
                                key={block.id}
                                block={block}
                                expanded={expanded.has(block.id)}
                                onToggle={toggle}
                              />
                            ))}
                          </div>
                        );
                      })}
                    </section>
                  );
                })}
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
