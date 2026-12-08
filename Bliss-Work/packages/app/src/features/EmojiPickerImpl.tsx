import EmojiPicker, { EmojiStyle, Theme } from "emoji-picker-react";

/**
 * The ONE module that imports `emoji-picker-react` (~337 kB raw / 84 kB gzip).
 *
 * EmojiPicker.tsx loads this through `React.lazy`, so the library is fetched the
 * first time somebody actually opens a picker — not when a chat, channel or call
 * route mounts the composer. Keep every other import of the library out of the
 * eager graph, or the split is silently undone (there is a bundle-closure check
 * for this; see docs/BLISSWORK_PERFORMANCE_REMEDIATION_REPORT.md).
 */
export default function EmojiPickerImpl({ onPick, isDark }: { onPick: (emoji: string) => void; isDark: boolean }) {
  return (
    <EmojiPicker
      onEmojiClick={(emoji) => onPick(emoji.emoji)}
      emojiStyle={EmojiStyle.NATIVE}
      theme={isDark ? Theme.DARK : Theme.LIGHT}
      width={EMOJI_PICKER_WIDTH}
      height={EMOJI_PICKER_HEIGHT}
      previewConfig={{ showPreview: false }}
      lazyLoadEmojis
    />
  );
}

export const EMOJI_PICKER_WIDTH = "min(350px, calc(100vw - 1rem))";
export const EMOJI_PICKER_HEIGHT = 420;
