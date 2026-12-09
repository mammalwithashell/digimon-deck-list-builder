import { useEffect, useCallback, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { useSwipeToDismiss } from '@/hooks/useSwipeToDismiss';

interface ModalProps {
  isOpen: boolean;
  onClose: () => void;
  title?: string;
  children: ReactNode;
}

export function Modal({ isOpen, onClose, title, children }: ModalProps) {
  const {
    offsetY,
    isSwiping,
    handlers: swipeHandlers,
  } = useSwipeToDismiss({
    onDismiss: onClose,
    enabled: isOpen,
  });

  const handleKeyDown = useCallback(
    (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    },
    [onClose],
  );

  useEffect(() => {
    if (isOpen) {
      document.addEventListener('keydown', handleKeyDown);
      return () => document.removeEventListener('keydown', handleKeyDown);
    }
  }, [isOpen, handleKeyDown]);

  if (!isOpen) return null;

  return createPortal(
    <div
      className="fixed inset-0 z-50 flex items-end md:items-center justify-center"
      onClick={onClose}
    >
      <div className="absolute inset-0 bg-black/60" />
      <div
        style={
          offsetY > 0
            ? {
                transform: `translateY(${offsetY}px)`,
                transition: isSwiping ? 'none' : 'transform 180ms ease',
              }
            : undefined
        }
        className="relative bg-[var(--surface)] border border-[var(--line-1)] rounded-t-2xl md:rounded-lg shadow-2xl max-w-2xl w-full md:mx-4 max-h-[85dvh] md:max-h-[80vh] flex flex-col"
        onClick={(e) => e.stopPropagation()}
      >
        {title && (
          <div {...swipeHandlers} className="border-b border-[var(--line-1)] shrink-0">
            <div className="hs-sheet-grabber" aria-hidden="true" />
            <div className="flex items-center justify-between px-4 py-3">
              <h2 className="text-lg font-semibold text-[var(--ink-0)]" style={{ fontFamily: 'var(--font-display)' }}>{title}</h2>
              <button
                onClick={onClose}
                className="min-w-[32px] min-h-[32px] flex items-center justify-center text-[var(--ink-2)] hover:text-[var(--ink-0)] text-xl leading-none"
              >
                &times;
              </button>
            </div>
          </div>
        )}
        <div className="overflow-y-auto p-4">{children}</div>
      </div>
    </div>,
    document.body,
  );
}
