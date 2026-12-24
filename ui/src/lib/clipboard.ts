/** Puts `text` on the clipboard; false where the page has none, as without a secure connection. */
export const copyText = async (text: string) => (await navigator.clipboard?.writeText(text).then(() => true, () => false)) ?? false
