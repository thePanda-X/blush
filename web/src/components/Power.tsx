// Turning the computer off from the web: a confirmation, then a countdown
// every browser sees, which any of them can call off.

import * as AlertDialog from "@radix-ui/react-alert-dialog";
import { Power } from "lucide-react";
import { power, useStore } from "../lib/store";
import { useNow } from "../lib/format";
import { Button } from "./ui";

export function ShutdownDialog({ open, onOpenChange }: { open: boolean; onOpenChange: (o: boolean) => void }) {
  const machine = useStore((s) => s.machine);
  const live = useStore((s) => s.hosts.length);
  return (
    <AlertDialog.Root open={open} onOpenChange={onOpenChange}>
      <AlertDialog.Portal>
        <AlertDialog.Overlay className="overlay" />
        <AlertDialog.Content className="dialog">
          <AlertDialog.Title className="flex items-center gap-2 font-medium text-fg">
            <Power size={16} className="text-bad" /> Shut down {machine || "this computer"}?
          </AlertDialog.Title>
          <AlertDialog.Description className="mt-2 text-muted">
            It turns off in 30 seconds; you can cancel until then.
            {live > 0 && ` ${live} running session${live === 1 ? "" : "s"} will stop (conversations are saved).`} Unsaved work in other
            apps is lost, and you'll need to be there to turn it back on.
          </AlertDialog.Description>
          <div className="mt-5 flex justify-end gap-2">
            <AlertDialog.Cancel asChild>
              <Button variant="ghost">Keep it on</Button>
            </AlertDialog.Cancel>
            <AlertDialog.Action asChild>
              <Button variant="danger" onClick={() => power("shutdown")} data-action="confirm-shutdown">
                <Power size={14} /> Shut down
              </Button>
            </AlertDialog.Action>
          </div>
        </AlertDialog.Content>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
}

export function ShutdownBanner() {
  const at = useStore((s) => s.powerAt);
  const machine = useStore((s) => s.machine);
  const now = useNow(at !== null, 500);
  if (at === null) return null;
  const left = Math.max(0, Math.ceil((at - now) / 1000));
  return (
    <div className="fixed right-0 bottom-0 left-0 z-40 flex justify-center px-3" style={{ paddingBottom: "max(0.75rem, env(safe-area-inset-bottom))" }}>
      <div className="flex items-center gap-3 rounded-lg border border-bad/50 bg-raised px-3 py-2 shadow-md" role="alert" data-shutdown>
        <Power size={15} className="shrink-0 text-bad" />
        <span className="text-fg2">
          {left > 0 ? `${machine || "This computer"} shuts down in ${left}s` : `Shutting ${machine || "the computer"} down…`}
        </span>
        {left > 0 && (
          <Button variant="outline" size="sm" onClick={() => power("cancel")} data-action="cancel-shutdown">
            Cancel
          </Button>
        )}
      </div>
    </div>
  );
}
