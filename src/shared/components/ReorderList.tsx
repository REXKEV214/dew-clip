import { MotionConfig, Reorder } from "framer-motion";
import type { ReactNode } from "react";

interface ReorderListProps<T> {
  values: T[];
  onReorder: (order: T[]) => void;
  className: string;
  children: ReactNode;
}

export function ReorderList<T>({ values, onReorder, className, children }: ReorderListProps<T>) {
  return (
    <MotionConfig reducedMotion="user">
      <Reorder.Group axis="y" values={values} onReorder={onReorder} className={className}>
        {children}
      </Reorder.Group>
    </MotionConfig>
  );
}
