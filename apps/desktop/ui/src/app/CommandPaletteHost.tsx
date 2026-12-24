import { useEffect, useMemo } from "react";
import { CommandPalette } from "@astryxdesign/core/CommandPalette";
import { createStaticSource } from "@astryxdesign/core/Typeahead";
import { useCopy, type Copy } from "../copy";

export type PaletteAction = {
  id: string;
  label: string;
};

type CommandPaletteHostProps = {
  isOpen: boolean;
  onOpenChange: (isOpen: boolean) => void;
  onChoose: (id: string) => void;
};

export function paletteActions(copy: Copy): PaletteAction[] {
  return [
  { id: "home", label: copy.navHome },
  { id: "add", label: copy.navAdd },
  { id: "search", label: copy.navSearch },
  { id: "ask", label: copy.navAsk },
  { id: "chatbot", label: copy.navChatbot },
  { id: "libraries", label: copy.navLibraries },
  { id: "connect", label: copy.navConnect },
  { id: "components", label: copy.navComponents },
  { id: "help", label: copy.navHelp },
  { id: "settings", label: copy.navSettings },
  { id: "repair", label: copy.repairTitle },
  ];
}

export function CommandPaletteHost({ isOpen, onOpenChange, onChoose }: CommandPaletteHostProps) {
  const copy = useCopy();
  const searchSource = useMemo(() => createStaticSource(paletteActions(copy)), [copy]);

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === "k") {
        event.preventDefault();
        onOpenChange(!isOpen);
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [isOpen, onOpenChange]);

  return (
    <CommandPalette
      isOpen={isOpen}
      onOpenChange={onOpenChange}
      searchSource={searchSource}
      label={copy.paletteLabel}
      emptySearchText={copy.paletteEmpty}
      onValueChange={(value) => {
        onChoose(value);
        onOpenChange(false);
      }}
    />
  );
}
