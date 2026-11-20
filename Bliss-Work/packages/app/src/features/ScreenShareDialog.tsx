import { useCallback, useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@taskboard/ui";
import { Modal } from "./Modal";
import type { ShareStartOptions } from "../lib/screenShareAudio";

/**
 * The confirmation every "Share screen" click goes through before the browser's
 * own picker opens.
 *
 * The audio box is ALWAYS unchecked when the dialog opens — it is reset each
 * time, never remembered — because sharing a computer's sound is a decision to
 * make fresh, not a setting to forget about. Nothing is captured until
 * Continue: the picker (and so `getDisplayMedia`) is started from that click,
 * which is also the fresh user gesture browsers require for it.
 */
export function ScreenShareDialog({
  open,
  onCancel,
  onContinue,
}: {
  open: boolean;
  onCancel: () => void;
  onContinue: (opts: ShareStartOptions) => void;
}) {
  const { t } = useTranslation("calls");
  const [audio, setAudio] = useState(false);
  const checkboxId = useId();
  const hintId = useId();

  const cancel = () => {
    setAudio(false);
    onCancel();
  };
  const proceed = () => {
    const chosen = audio;
    setAudio(false);
    onContinue({ audio: chosen });
  };

  return (
    <Modal
      open={open}
      onClose={cancel}
      title={t("screenShare.dialog.title")}
      footer={
        <div className="flex justify-end gap-2">
          <Button type="button" variant="secondary" onClick={cancel}>
            {t("screenShare.dialog.cancel")}
          </Button>
          <Button type="button" variant="primary" onClick={proceed}>
            {t("screenShare.dialog.continue")}
          </Button>
        </div>
      }
    >
      <p className="text-sm leading-relaxed text-muted">{t("screenShare.dialog.description")}</p>
      <div className="mt-4 flex items-start gap-3 rounded-xl border border-border bg-surface-2 p-3">
        <input
          id={checkboxId}
          type="checkbox"
          checked={audio}
          onChange={(e) => setAudio(e.target.checked)}
          aria-describedby={hintId}
          className="mt-0.5 h-4 w-4 shrink-0"
        />
        <div className="min-w-0">
          <label htmlFor={checkboxId} className="cursor-pointer text-sm font-medium text-fg">
            {t("screenShare.dialog.audioLabel")}
          </label>
          <p id={hintId} className="mt-0.5 text-xs leading-relaxed text-muted">
            {t("screenShare.dialog.audioHint")}
          </p>
        </div>
      </div>
    </Modal>
  );
}

/**
 * Gate a share-start behind the dialog.
 *
 * `request()` is what the Share Screen control calls: when nothing is being
 * shared it opens the dialog, and when a share is already running it stops it
 * straight away (stopping never asks for confirmation). `dialogProps` is
 * spread onto <ScreenShareDialog/>.
 */
export function useShareDialog(sharing: boolean, start: (opts: ShareStartOptions) => void, stop: () => void) {
  const [open, setOpen] = useState(false);
  const request = useCallback(() => {
    if (sharing) stop();
    else setOpen(true);
  }, [sharing, stop]);
  const dialogProps = {
    open,
    onCancel: () => setOpen(false),
    onContinue: (opts: ShareStartOptions) => {
      setOpen(false);
      start(opts);
    },
  };
  return { request, dialogProps };
}
