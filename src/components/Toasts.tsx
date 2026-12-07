import { ToastItem } from "../hooks";
import { Icon } from "./ui";

export function Toasts({ toasts, onDismiss }: { toasts: ToastItem[]; onDismiss: (id: number) => void }) {
  return (
    <div className="toasts" role="status" aria-live="polite">
      {toasts.map((t) => (
        <div key={t.id} className={`toast ${t.isError ? "error" : ""}`} onClick={() => onDismiss(t.id)}>
          <Icon name={t.isError ? "close" : "check"} size={15} />
          <span>{t.text}</span>
        </div>
      ))}
    </div>
  );
}
