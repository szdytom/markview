import messages from "../../l10n/messages.json";

export { messages };
export type Message = keyof typeof messages;
export type MessageArg = string | number;

export function webviewText() {
  const bundle = JSON.parse(
    document.documentElement.dataset.l10n ?? "{}",
  ) as Record<string, string>;
  return (key: Message, ...args: MessageArg[]): string => {
    const source = messages[key];
    return (bundle[source] ?? source).replace(
      /\{(\d+)\}/g,
      (placeholder, index: string) =>
        String(args[Number(index)] ?? placeholder),
    );
  };
}
