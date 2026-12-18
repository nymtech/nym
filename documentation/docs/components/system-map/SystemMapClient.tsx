"use client";

import { type ReactNode, useEffect, useRef, useState } from "react";
import {
  AREAS,
  AREA_LABELS,
  OPERATORS,
  OPERATOR_LABELS,
  type Area,
  type Operator,
  type Block,
} from "lib/system-map/types";

// Text match on title, body text, operator and area, all case-insensitive.
function matches(block: Block, q: string): boolean {
  if (!q) return true;
  const opLabel = block.operator ? OPERATOR_LABELS[block.operator] : "";
  const areaLabel =
    block.area === "consumers" ? "consumers" : AREA_LABELS[block.area];
  return [
    block.title,
    block.text,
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
}: {
  block: Block;
  expanded: boolean;
  onToggle: (id: string) => void;
}) {
  return (
    <div className="system-map-block">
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
        </span>
      </button>
      {/* Always in the DOM, so the static HTML and the site search hold the text. */}
      <div className="system-map-block-body" hidden={!expanded}>
        {block.body}
      </div>
    </div>
  );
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

  const rootRef = useRef<HTMLDivElement | null>(null);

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

  const filtered = blocks.filter((b) => matches(b, q));
  const consumers = filtered.filter((b) => b.area === "consumers");
  const matrix = filtered.filter((b) => b.area !== "consumers");

  const presentOperators = OPERATORS.filter((op) =>
    blocks.some((b) => b.area !== "consumers" && b.operator === op),
  );
  const rowOf = (op: Operator) => presentOperators.indexOf(op) + 2;
  const colOf = (area: Area) => AREAS.indexOf(area) + 2;

  const cellBlocks = (op: Operator, area: Area) =>
    matrix.filter((b) => b.operator === op && b.area === area);

  // Fullscreen acts as a modal dialog: Escape closes it, and Tab cycles through
  // the map's own controls so focus cannot reach the page hidden behind it.
  useEffect(() => {
    if (!fullscreen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") return setFullscreen(false);
      const root = rootRef.current;
      if (e.key !== "Tab" || !root) return;
      // Only visible controls: hidden area heads and collapsed cells must not end the cycle.
      const items = [...root.querySelectorAll<HTMLElement>("button, input, a[href]")].filter(
        (el) => el.getClientRects().length > 0,
      );
      if (items.length === 0) return;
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
          <div className="system-map-stage">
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
