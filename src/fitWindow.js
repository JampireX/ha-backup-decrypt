import { useEffect } from 'react';
import { LogicalSize, PhysicalPosition, currentMonitor, getCurrentWindow } from '@tauri-apps/api/window';

/** Free space kept between the window and the screen edges, in logical pixels. */
const SCREEN_MARGIN = 12;
/** Difference in logical pixels treated as the same height (rounding of physical pixels). */
const TOLERANCE = 2;
/** Same as `minHeight` of the window in tauri.conf.json. */
const MIN_HEIGHT = 90;

/**
 * Keeps the window exactly as tall as its content: the window opens at that height and grows or
 * shrinks when cards appear or disappear, never taller than the screen (the content scrolls then)
 * and never past its bottom edge. Once the user drags the window to another height, it is left alone.
 *
 * `measure` returns the height the page needs, in CSS pixels. `onFirstFit` runs once the window
 * has its first height, so it can be shown without visibly resizing.
 */
export function useFitWindow(measure, observed, onFirstFit) {
  useEffect(() => {
    const win = getCurrentWindow();
    let expected = null;
    let manual = false;
    let frame = 0;
    let running = false;
    let again = false;
    let first = true;
    let disposed = false;

    async function fit() {
      if (running) {
        again = true;
        return;
      }
      running = true;
      try {
        // Minimized windows report a zero height; maximized ones keep the size Windows gave them.
        if (!manual && !(await win.isMaximized()) && !(await win.isMinimized())) {
          await resize();
        }
      } catch {
        // The window keeps its size; the page still scrolls.
      } finally {
        running = false;
        if (first && !disposed) {
          first = false;
          onFirstFit?.();
        }
        if (again && !disposed) {
          again = false;
          schedule();
        }
      }
    }

    async function resize() {
      const needed = Math.max(MIN_HEIGHT, Math.ceil(measure()));
      const [monitor, scale, position, outer, inner] = await Promise.all([
        currentMonitor(),
        win.scaleFactor(),
        win.outerPosition(),
        win.outerSize(),
        win.innerSize(),
      ]);
      const chrome = outer.height - inner.height;
      let height = needed;
      let top = position.y;
      if (monitor) {
        const area = monitor.workArea;
        const margin = Math.round(SCREEN_MARGIN * scale);
        const maxOuter = area.size.height - 2 * margin;
        const outerHeight = Math.min(Math.round(needed * scale) + chrome, maxOuter);
        height = (outerHeight - chrome) / scale;
        const bottomLimit = area.position.y + area.size.height - margin;
        if (top + outerHeight > bottomLimit) top = Math.max(area.position.y + margin, bottomLimit - outerHeight);
      }
      if (Math.abs(height - window.innerHeight) < TOLERANCE && top === position.y) return;
      expected = height;
      await win.setSize(new LogicalSize(window.innerWidth, height));
      if (top !== position.y) await win.setPosition(new PhysicalPosition(position.x, top));
    }

    function schedule() {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(fit);
    }

    const observer = new ResizeObserver(schedule);
    for (const element of observed()) if (element) observer.observe(element);
    const unlisten = win.onResized(async () => {
      if (expected == null || running || Math.abs(window.innerHeight - expected) <= TOLERANCE) return;
      // Minimizing or maximizing is not a manual resize: fitting resumes after restoring.
      try {
        if ((await win.isMinimized()) || (await win.isMaximized())) return;
      } catch {
        return;
      }
      // A height we did not ask for means the user resized the window by hand.
      if (!running && Math.abs(window.innerHeight - expected) > TOLERANCE) manual = true;
    });
    schedule();

    return () => {
      disposed = true;
      cancelAnimationFrame(frame);
      observer.disconnect();
      unlisten.then((stop) => stop());
    };
    // The callbacks read refs, so the effect is set up once.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
}
