/** Sitúa avisos junto a su respuesta sin alterar los cursores ni perder páginas parciales. */
export function orderNotices<T extends { id: string; notice_for?: string; system?: boolean; bot_id: string | null }>(messages: T[]): T[] {
  const replies = new Set(messages.filter((message) => !message.system && message.bot_id).map((message) => message.id));
  const grouped = new Map<string, T[]>();
  for (const message of messages) {
    if (message.system && message.notice_for && replies.has(message.notice_for)) {
      const notices = grouped.get(message.notice_for) ?? [];
      notices.push(message);
      grouped.set(message.notice_for, notices);
    }
  }
  for (const notices of grouped.values()) notices.sort((a, b) => a.id.localeCompare(b.id));
  return messages.flatMap((message) => {
    if (message.notice_for && grouped.get(message.notice_for)?.includes(message)) return [];
    return [...(grouped.get(message.id) ?? []), message];
  });
}
