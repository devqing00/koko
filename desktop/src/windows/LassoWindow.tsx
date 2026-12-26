import { useEffect, useState } from 'react';
import { LassoOverlay } from '../components/LassoOverlay';
import { ScreenAnnotations, type ScreenAnnotation } from '../components/ScreenAnnotations';
import { ipcInvoke, ipcListen, isTauri } from '../lib/ipc';
import type { HitRect } from '../lib/schema';

interface AnnotationsPayload {
  items?: ScreenAnnotation[];
  batch_id?: number;
}

interface LassoStateResp {
  mode: 'idle' | 'lasso' | 'annotate';
  annotations?: AnnotationsPayload | null;
}

export function LassoWindow() {
  const [mode, setMode] = useState<'idle' | 'lasso' | 'annotate'>('idle');
  const [annotations, setAnnotations] = useState<{ items: ScreenAnnotation[]; batchId: number }>({
    items: [],
    batchId: 0,
  });

  useEffect(() => {
    if (!isTauri()) return;
    let alive = true;

    void ipcInvoke<LassoStateResp>('get_lasso_state')
      .then((res) => {
        if (!alive) return;
        setMode(res.mode || 'idle');
        if (res.annotations?.items?.length) {
          setAnnotations({
            items: res.annotations.items,
            batchId: res.annotations.batch_id ?? Date.now(),
          });
        }
      })
      .catch(() => {});

    const unlisteners: (() => void)[] = [];
    void ipcListen<{ mode?: 'idle' | 'lasso' | 'annotate' }>('koko://lasso-mode', (payload) => {
      if (alive && payload.mode) setMode(payload.mode);
    }).then((u) => unlisteners.push(u));

    void ipcListen<AnnotationsPayload>('koko://annotations', (payload) => {
      if (!alive) return;
      if (payload.items?.length) {
        setAnnotations({
          items: payload.items,
          batchId: payload.batch_id ?? Date.now(),
        });
        setMode('annotate');
      } else {
        setAnnotations({ items: [], batchId: Date.now() });
      }
    }).then((u) => unlisteners.push(u));

    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        void ipcInvoke('cancel_lasso');
      }
    };
    window.addEventListener('keydown', onKey);

    return () => {
      alive = false;
      window.removeEventListener('keydown', onKey);
      unlisteners.forEach((fn) => fn());
    };
  }, []);

  const handleComplete = (rect: HitRect) => {
    setMode('idle');
    void ipcInvoke('finish_lasso', { rect });
  };

  const handleFullScreen = () => {
    setMode('idle');
    void ipcInvoke('finish_lasso', { rect: null });
  };

  const handleCancel = () => {
    setMode('idle');
    void ipcInvoke('cancel_lasso');
  };

  return (
    <main className="lasso-win-root">
      {mode === 'lasso' && (
        <>
          <LassoOverlay
            active
            onComplete={handleComplete}
            onCancel={handleCancel}
            onGazeMove={() => {}}
          />
          <button
            type="button"
            className="lasso-fullscreen-btn"
            onClick={handleFullScreen}
          >
            Capture full screen
          </button>
        </>
      )}
      {mode === 'annotate' && annotations.items.length > 0 && (
        <ScreenAnnotations items={annotations.items} batchId={annotations.batchId} />
      )}
    </main>
  );
}
