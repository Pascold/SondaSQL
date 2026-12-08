import { CircleX, RotateCcw } from "lucide-react";
import { Component, type ErrorInfo, type ReactNode } from "react";

import { Button } from "@/components/ui/button";
import { useI18n } from "@/lib/i18n";

interface State {
  error: Error | null;
}

/** Keeps an error in one part of the window from emptying all of it: the
 *  part shows the error and can be tried again. */
export class ErrorBoundary extends Component<{ children: ReactNode }, State> {
  state: State = { error: null };

  static getDerivedStateFromError(error: Error): State {
    return { error };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error(error, info.componentStack);
  }

  render() {
    if (this.state.error) {
      return <Failed error={this.state.error} retry={() => this.setState({ error: null })} />;
    }
    return this.props.children;
  }
}

function Failed({ error, retry }: { error: Error; retry: () => void }) {
  const { t } = useI18n();
  return (
    <div className="grid h-full place-items-center p-6">
      <div className="max-w-xl space-y-3 text-center">
        <CircleX className="mx-auto size-6 text-destructive" />
        <p className="text-sm font-medium">{t("shell.crash_title")}</p>
        <p className="selectable font-mono text-xs break-words text-muted-foreground">{error.message}</p>
        <Button size="sm" variant="outline" className="gap-1.5" onClick={retry}>
          <RotateCcw className="size-3.5" />
          {t("shell.crash_retry")}
        </Button>
      </div>
    </div>
  );
}
