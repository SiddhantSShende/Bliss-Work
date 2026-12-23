import { useRef, useState } from "react";
import { Check, Moon, MoreVertical, Sun } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button, THEMES, customThemeGradient, darkCounterpart, useTheme, type CustomTheme, type ThemeDef } from "@taskboard/ui";
import { usePopupDismiss } from "../lib/usePopupDismiss";
import { useMenuKeyboard } from "../lib/useMenuKeyboard";
import { AnchoredPopover } from "../features/AnchoredPopover";

/** 3-dot menu next to "Theme": pick Light/Dark appearance and one of the
 *  app's six named accent themes. Each row's swatch is a live miniature
 *  rendered with that theme's own CSS classes, so it reads straight off
 *  theme.css instead of a colour list duplicated here. */
export function ThemeMenu() {
  const { t } = useTranslation("settings");
  const { theme, isDark, toggle, setTheme, customTheme, customThemeActive, saveCustomTheme } = useTheme();
  const [open, setOpen] = useState(false);
  const [editing, setEditing] = useState(false);
  const panelRef = useRef<HTMLDivElement>(null);
  const close = () => {
    setOpen(false);
    setEditing(false);
  };
  const wrap = usePopupDismiss<HTMLDivElement>(open || editing, close, [panelRef]);
  useMenuKeyboard(open, panelRef, close);
  // THEMES only lists each family's light id (see themes.ts), so comparing
  // `theme` straight against `opt.id` would leave every row unchecked while
  // in Dark mode. Reduce `theme` to its light-mode id first — the family the
  // active theme belongs to, independent of which mode it's currently in.
  // While the custom theme is active NO preset is selected — `theme` still
  // holds the preset it was layered over, and checking that row too is what
  // put a ✓ on both it and Custom.
  const activeFamily = customThemeActive ? null : isDark ? darkCounterpart(theme) : theme;

  const beginEditing = () => setEditing(true);
  const cancelEditing = () => setEditing(false);

  if (editing) {
    return (
      <div ref={wrap} className="relative">
        <button
          type="button"
          onClick={cancelEditing}
          title={t("settings:theme.custom.cancel")}
          aria-label={t("settings:theme.custom.cancel")}
          className="flex items-center rounded-lg p-1.5 text-muted transition-colors hover:bg-surface-2 hover:text-fg"
        >
          <MoreVertical size={18} />
        </button>
        <AnchoredPopover
          anchor={wrap}
          panelRef={panelRef}
          gap={6}
          className="w-72 overflow-y-auto rounded-xl border border-border bg-surface shadow-card"
        >
          <CustomThemeBuilder
            initial={customTheme}
            onCancel={cancelEditing}
            onSave={(next) => {
              saveCustomTheme(next);
              setEditing(false);
            }}
          />
        </AnchoredPopover>
      </div>
    );
  }

  return (
    <div ref={wrap} className="relative">
      <button
        type="button"
        onClick={() => (open ? close() : setOpen(true))}
        title={t("settings:theme.changeTheme")}
        aria-label={t("settings:theme.changeTheme")}
        aria-haspopup="menu"
        aria-expanded={open}
        className="flex items-center rounded-lg p-1.5 text-muted transition-colors hover:bg-surface-2 hover:text-fg"
      >
        <MoreVertical size={18} />
      </button>
      {open && (
        <AnchoredPopover
          anchor={wrap}
          panelRef={panelRef}
          gap={6}
          role="menu"
          aria-label={t("settings:theme.menuLabel")}
          className="w-72 overflow-y-auto rounded-xl border border-border bg-surface p-1.5 shadow-card"
        >
          <div className="flex gap-1 p-1">
            <AppearanceOption icon={<Sun size={14} />} label={t("settings:theme.light")} active={!isDark} onClick={() => isDark && toggle()} />
            <AppearanceOption icon={<Moon size={14} />} label={t("settings:theme.dark")} active={isDark} onClick={() => !isDark && toggle()} />
          </div>
          <div className="my-1 h-px bg-border/60" />
          {THEMES.map((opt) => (
            <button
              key={opt.id}
              type="button"
              role="menuitemradio"
              aria-checked={opt.id === activeFamily}
              onClick={() => {
                // Preserve the current Light/Dark choice — picking an accent
                // here must not silently flip appearance back to Light.
                setTheme(isDark ? darkCounterpart(opt.id) : opt.id);
                close();
              }}
              className="flex w-full items-center gap-3 rounded-lg px-2 py-2 text-left transition-colors hover:bg-surface-2"
            >
              <ThemeSwatch theme={opt} />
              <span className="min-w-0 flex-1 truncate text-sm font-medium text-fg">{opt.name}</span>
              {opt.id === activeFamily && <Check size={16} className="shrink-0 text-accent-ink" />}
            </button>
          ))}
          <div className="my-1 h-px bg-border/60" />
          {customTheme && (
            <button
              type="button"
              role="menuitemradio"
              aria-checked={customThemeActive}
              onClick={() => saveCustomTheme(customTheme)}
              className="flex w-full items-center gap-3 rounded-lg px-2 py-2 text-left transition-colors hover:bg-surface-2"
            >
              <span className="h-9 w-14 shrink-0 rounded-md border border-border" style={{ background: customThemeGradient(customTheme.colors) }} />
              <span className="min-w-0 flex-1 truncate text-sm font-medium text-fg">{t("settings:theme.custom.label")}</span>
              {customThemeActive && <Check size={16} className="shrink-0 text-accent-ink" />}
            </button>
          )}
          <button
            type="button"
            onClick={beginEditing}
            className="mt-1 flex w-full items-center justify-center rounded-lg border border-dashed border-border px-2 py-2 text-sm font-medium text-accent-ink transition-colors hover:bg-accent-soft"
          >
            {customTheme ? t("settings:theme.custom.edit") : t("settings:theme.custom.create")}
          </button>
        </AnchoredPopover>
      )}
    </div>
  );
}

function CustomThemeBuilder({
  initial,
  onCancel,
  onSave,
}: {
  initial: CustomTheme | null;
  onCancel: () => void;
  onSave: (theme: CustomTheme) => void;
}) {
  const { t } = useTranslation("settings");
  const [colors, setColors] = useState<string[]>(initial?.colors ?? ["#6366f1"]);

  const setColorCount = (count: number) => {
    setColors((current) => Array.from({ length: count }, (_, index) => current[index] ?? current[current.length - 1] ?? "#6366f1"));
  };

  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        onSave({ colors });
      }}
      className="w-full p-3"
    >
      <div className="mb-3 text-sm font-semibold text-fg">{t("settings:theme.custom.title")}</div>
      <div className="flex items-center justify-between text-xs font-medium text-muted">
        <span>{t("settings:theme.custom.colors")}</span>
        <div className="flex gap-1">
          {[1, 2, 3].map((count) => (
            <button
              key={count}
              type="button"
              onClick={() => setColorCount(count)}
              className={`h-7 w-7 rounded-md border text-xs ${colors.length === count ? "border-accent bg-accent-soft text-accent-ink" : "border-border text-muted"}`}
            >
              {count}
            </button>
          ))}
        </div>
      </div>
      <div className="mt-2 flex gap-2">
        {colors.map((color, index) => (
          <label key={index} className="flex min-w-0 flex-1 flex-col gap-1 text-[11px] text-muted">
            {t("settings:theme.custom.color", { number: index + 1 })}
            <input
              type="color"
              value={color}
              onChange={(event) => setColors((current) => current.map((value, colorIndex) => colorIndex === index ? event.target.value : value))}
              className="h-10 w-full cursor-pointer rounded-lg border border-border-strong bg-surface p-1"
            />
          </label>
        ))}
      </div>
      <div className="mt-3 h-16 rounded-lg border border-border" style={{ background: customThemeGradient(colors) }} aria-label={t("settings:theme.custom.preview")} />
      <div className="mt-3 flex justify-end gap-2">
        <Button type="button" variant="subtle" size="sm" onClick={onCancel}>{t("settings:theme.custom.cancel")}</Button>
        <Button type="submit" size="sm">{t("settings:theme.custom.save")}</Button>
      </div>
    </form>
  );
}

/** Light/Dark segmented control — reuses ThemeProvider's own `toggle` (same
 *  one Profile → Dark Mode calls) rather than a second appearance concept, so
 *  the two entry points can never disagree about what "dark" means. */
function AppearanceOption({
  icon,
  label,
  active,
  onClick,
}: {
  icon: React.ReactNode;
  label: string;
  active: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      role="menuitemradio"
      aria-checked={active}
      onClick={onClick}
      className={`flex flex-1 items-center justify-center gap-1.5 rounded-lg py-1.5 text-xs font-medium transition-colors ${
        active
          ? "bg-gradient-to-br from-brand-from via-brand-mid to-brand-to text-accent-fg"
          : "text-muted hover:bg-surface-2 hover:text-fg"
      }`}
    >
      {icon}
      {label}
    </button>
  );
}

/** Miniature preview uses the preset's static palette, not inherited CSS vars. */
function ThemeSwatch({ theme }: { theme: ThemeDef }) {
  const { background, surface, surface2, border, brandFrom, brandTo } = theme.preview;
  return (
    <span
      className="flex h-9 w-14 shrink-0 overflow-hidden rounded-md border"
      style={{ backgroundColor: background, borderColor: border }}
    >
      <span className="h-full w-3 shrink-0" style={{ backgroundColor: surface2 }} />
      <span className="flex flex-1 items-end justify-end p-1" style={{ backgroundColor: surface }}>
        <span
          className="h-2 w-2 rounded-full"
          style={{ background: `linear-gradient(135deg, ${brandFrom}, ${brandTo})` }}
        />
      </span>
    </span>
  );
}
