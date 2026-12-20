import { forwardRef, useId, type ButtonHTMLAttributes, type ReactNode } from "react";
import { AlertCircle, ChevronRight, FlaskConical } from "lucide-react";
import type { Tone } from "../lib/format";

const cx = (...c: (string | false | null | undefined)[]) => c.filter(Boolean).join(" ");

type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: "primary" | "secondary" | "ghost" | "danger";
  size?: "sm" | "md";
  pending?: boolean;
};

export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = "secondary", size = "md", pending, className, children, disabled, ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      type="button"
      disabled={disabled || pending}
      aria-busy={pending || undefined}
      className={cx(
        "inline-flex items-center justify-center gap-1.5 rounded-md font-medium whitespace-nowrap transition-colors duration-150 disabled:opacity-50 disabled:pointer-events-none",
        size === "sm" ? "h-6 px-2 text-xs" : "h-7 px-2.5 text-[13px]",
        variant === "primary" && "bg-accent text-accent-ink hover:brightness-110",
        variant === "secondary" && "border border-line bg-surface hover:bg-hover",
        variant === "ghost" && "hover:bg-hover text-ink-2 hover:text-ink",
        variant === "danger" && "border border-line bg-surface text-bad hover:bg-hover",
        className,
      )}
      {...rest}
    >
      {children}
    </button>
  );
});

export function IconButton({ label, children, className, ...rest }: ButtonHTMLAttributes<HTMLButtonElement> & { label: string }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      className={cx("inline-flex h-7 w-7 items-center justify-center rounded-md text-ink-2 hover:bg-hover hover:text-ink transition-colors", className)}
      {...rest}
    >
      {children}
    </button>
  );
}

const toneClass: Record<Tone, string> = {
  ok: "bg-ok",
  warn: "bg-warn",
  bad: "bg-bad",
  muted: "bg-ink-3",
};

export function StatusDot({ tone, label }: { tone: Tone; label?: string }) {
  return <span role={label ? "img" : undefined} aria-label={label} className={cx("inline-block h-1.5 w-1.5 shrink-0 rounded-full", toneClass[tone])} />;
}

export function Badge({ children, tone = "muted" }: { children: ReactNode; tone?: Tone | "accent" }) {
  return (
    <span
      className={cx(
        "inline-flex h-[18px] items-center gap-1 rounded px-1.5 text-2xs font-medium",
        tone === "muted" && "bg-hover text-ink-2",
        tone === "ok" && "bg-ok/12 text-ok",
        tone === "warn" && "bg-warn/15 text-warn",
        tone === "bad" && "bg-bad/12 text-bad",
        tone === "accent" && "bg-accent/12 text-accent",
      )}
    >
      {children}
    </span>
  );
}

export function SectionHeader({ title, description, actions }: { title: string; description?: ReactNode; actions?: ReactNode }) {
  return (
    <div className="mb-2 flex items-end justify-between gap-4">
      <div>
        <h2 className="text-[13px] font-semibold text-ink">{title}</h2>
        {description && <p className="mt-0.5 text-xs text-ink-2">{description}</p>}
      </div>
      {actions && <div className="flex shrink-0 items-center gap-1.5">{actions}</div>}
    </div>
  );
}

export function Panel({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cx("rounded-lg border border-line bg-surface", className)}>{children}</div>;
}

export function PageTitle({ title, description, actions }: { title: string; description?: string; actions?: ReactNode }) {
  return (
    <header className="mb-5 flex items-start justify-between gap-4">
      <div>
        <h1 className="text-base font-semibold tracking-tight">{title}</h1>
        {description && <p className="mt-0.5 text-xs text-ink-2">{description}</p>}
      </div>
      {actions && <div className="flex items-center gap-1.5">{actions}</div>}
    </header>
  );
}

export function EmptyState({ title, children, action }: { title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className="flex flex-col items-start gap-1 px-4 py-5">
      <p className="text-[13px] font-medium">{title}</p>
      {children && <div className="max-w-prose text-xs text-ink-2">{children}</div>}
      {action && <div className="mt-2">{action}</div>}
    </div>
  );
}

export function ErrorState({ message, onRetry }: { message: string; onRetry?: () => void }) {
  return (
    <div role="alert" className="flex items-start gap-2 rounded-md border border-bad/30 bg-bad/5 px-3 py-2 text-xs text-ink">
      <AlertCircle size={14} className="mt-px shrink-0 text-bad" aria-hidden />
      <div className="flex-1" data-selectable>
        {message}
      </div>
      {onRetry && (
        <Button size="sm" variant="ghost" onClick={onRetry}>
          Retry
        </Button>
      )}
    </div>
  );
}

export function InlineNote({ children }: { children: ReactNode }) {
  return <p className="text-xs text-ink-2">{children}</p>;
}

export function Skeleton({ className }: { className?: string }) {
  return <div aria-hidden className={cx("skeleton", className)} />;
}

export function Toggle({
  checked,
  onChange,
  label,
  description,
  disabled,
}: {
  checked: boolean;
  onChange: (v: boolean) => void;
  label: string;
  description?: ReactNode;
  disabled?: boolean;
}) {
  const id = useId();
  return (
    <div className="flex items-start justify-between gap-6 py-2">
      <div>
        <label htmlFor={id} className="text-[13px]">
          {label}
        </label>
        {description && <p className="text-xs text-ink-2">{description}</p>}
      </div>
      <button
        id={id}
        type="button"
        role="switch"
        aria-checked={checked}
        disabled={disabled}
        onClick={() => onChange(!checked)}
        className={cx(
          "relative mt-0.5 h-[18px] w-8 shrink-0 rounded-full p-0 transition-colors duration-150 disabled:opacity-50",
          checked ? "bg-accent" : "bg-line-strong",
        )}
      >
        <span
          className={cx(
            "absolute left-0 top-[2px] h-[14px] w-[14px] rounded-full bg-white shadow-sm transition-transform duration-150",
            checked ? "translate-x-[16px]" : "translate-x-[2px]",
          )}
        />
      </button>
    </div>
  );
}

export function Field({ label, hint, children, htmlFor }: { label: string; hint?: ReactNode; children: ReactNode; htmlFor?: string }) {
  return (
    <div className="flex flex-col gap-1">
      <label htmlFor={htmlFor} className="text-xs font-medium text-ink-2">
        {label}
      </label>
      {children}
      {hint && <p className="text-2xs text-ink-3">{hint}</p>}
    </div>
  );
}

export const inputClass =
  "h-7 rounded-md border border-line bg-surface px-2 text-[13px] text-ink placeholder:text-ink-3 focus:border-accent focus:outline-none disabled:opacity-50";

export function SettingRow({ label, description, children }: { label: string; description?: ReactNode; children: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-6 py-2">
      <div>
        <div className="text-[13px]">{label}</div>
        {description && <p className="text-xs text-ink-2">{description}</p>}
      </div>
      <div className="shrink-0">{children}</div>
    </div>
  );
}

export function Segmented<T extends string | number>({
  value,
  options,
  onChange,
  label,
}: {
  value: T;
  options: { value: T; label: string }[];
  onChange: (v: T) => void;
  label: string;
}) {
  return (
    <div role="radiogroup" aria-label={label} className="inline-flex rounded-md border border-line bg-raised p-0.5">
      {options.map((o) => (
        <button
          key={String(o.value)}
          type="button"
          role="radio"
          aria-checked={o.value === value}
          onClick={() => onChange(o.value)}
          className={cx(
            "h-6 whitespace-nowrap rounded px-2.5 text-xs transition-colors",
            o.value === value ? "bg-surface text-ink shadow-[0_0_0_1px_var(--line)]" : "text-ink-2 hover:text-ink",
          )}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}

export function SimulationBanner({ compact }: { compact?: boolean }) {
  return (
    <div
      role="status"
      className={cx(
        "flex items-center gap-1.5 border-b border-warn/30 bg-warn/10 text-warn",
        compact ? "px-3 py-1 text-2xs" : "px-4 py-1.5 text-xs",
      )}
    >
      <FlaskConical size={12} aria-hidden />
      <span className="font-medium">Simulation mode</span>
      <span className="text-ink-2">All data is synthetic. No provider is contacted.</span>
    </div>
  );
}

/** Collapsed-by-default section for detail most people don't need. */
export function Advanced({ label = "Advanced", children, className }: { label?: string; children: ReactNode; className?: string }) {
  return (
    <details className={cx("group", className)}>
      <summary className="flex cursor-pointer list-none items-center gap-1 py-1.5 text-xs text-ink-2 hover:text-ink [&::-webkit-details-marker]:hidden">
        <ChevronRight size={12} aria-hidden className="transition-transform duration-150 group-open:rotate-90" />
        {label}
      </summary>
      <div className="fade-in">{children}</div>
    </details>
  );
}

export { cx };
