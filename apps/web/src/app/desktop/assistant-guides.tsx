"use client";

import { useRef, useState, type KeyboardEvent } from "react";

import { CopyButton } from "../../components/copy-button";
import { ASSISTANT_GUIDES, FIRST_PROMPT, type AssistantId } from "./desktop-copy";

/** One assistant at a time, the same tablist pattern as the developers page. */
export function AssistantGuides() {
  const [active, setActive] = useState<AssistantId>("claude");
  const tabs = useRef<Partial<Record<AssistantId, HTMLButtonElement | null>>>({});
  const guide = ASSISTANT_GUIDES.find((item) => item.id === active) ?? ASSISTANT_GUIDES[0];

  function select(id: AssistantId, moveFocus: boolean) {
    setActive(id);
    if (moveFocus) tabs.current[id]?.focus();
  }

  function onTabsKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    const index = ASSISTANT_GUIDES.findIndex((item) => item.id === active);
    const last = ASSISTANT_GUIDES.length - 1;
    let next = -1;
    if (event.key === "ArrowRight" || event.key === "ArrowDown") next = index === last ? 0 : index + 1;
    else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = index === 0 ? last : index - 1;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = last;
    if (next < 0) return;
    event.preventDefault();
    const target = ASSISTANT_GUIDES[next];
    if (target) select(target.id, true);
  }

  if (guide === undefined) return null;

  return (
    <div className="dev-setup">
      <div role="tablist" aria-label="Assistants" className="dev-tabs" onKeyDown={onTabsKeyDown}>
        {ASSISTANT_GUIDES.map((item) => {
          const selected = item.id === active;
          return (
            <button
              key={item.id}
              ref={(node) => {
                tabs.current[item.id] = node;
              }}
              type="button"
              role="tab"
              id={`desktop-tab-${item.id}`}
              className="dev-tab"
              aria-selected={selected}
              aria-controls="desktop-assistant-panel"
              tabIndex={selected ? 0 : -1}
              onClick={() => select(item.id, false)}
            >
              {item.label}
            </button>
          );
        })}
      </div>
      <section
        role="tabpanel"
        id="desktop-assistant-panel"
        aria-labelledby={`desktop-tab-${guide.id}`}
        className="dev-panel desktop-guide"
      >
        <ol className="desktop-guide-steps">
          {guide.steps.map((step) => (
            <li key={step}>{step}</li>
          ))}
        </ol>
        <p className="dev-step">
          <strong>What changes:</strong> {guide.changes}
        </p>
        <p className="dev-step">
          <strong>Undo:</strong> {guide.undo}
        </p>
        {guide.id === "chatgpt" ? null : (
          <div className="desktop-prompt">
            <h3 className="desktop-prompt-title">First prompt</h3>
            <p className="endpoint-url">
              <code>{FIRST_PROMPT}</code>
            </p>
            <CopyButton label="Copy prompt" value={FIRST_PROMPT} className="btn" />
          </div>
        )}
      </section>
    </div>
  );
}
