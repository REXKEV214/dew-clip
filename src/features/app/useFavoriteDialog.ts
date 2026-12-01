import { useCallback, useRef, useState } from "react";
import type { ClipboardEntry } from "../../shared/types";
import type { ModalHandoff } from "../../shared/lib/nativeMenu";

export const useFavoriteDialog = () => {
  const [favoriteDialog, setFavoriteDialog] = useState<{
    item: ClipboardEntry; headingKey: string; handoff?: ModalHandoff;
  } | null>(null);
  const favoriteDialogOpen = useRef(false);
  const addFavorite = useCallback((item: ClipboardEntry, headingKey: string, handoff?: ModalHandoff) => {
    if (favoriteDialogOpen.current) return false;
    favoriteDialogOpen.current = true;
    setFavoriteDialog({ item, headingKey, handoff });
    return true;
  }, []);
  const closeFavoriteDialog = useCallback(() => {
    favoriteDialogOpen.current = false;
    setFavoriteDialog(null);
  }, []);

  return { favoriteDialog, addFavorite, closeFavoriteDialog };
};
