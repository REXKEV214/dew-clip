import { useRef, useState } from "react";

export const useSubmission = () => {
  const inFlight = useRef(false);
  const [submitting, setSubmitting] = useState(false);
  const submit = async (action: () => Promise<unknown>) => {
    if (inFlight.current) return;
    inFlight.current = true;
    setSubmitting(true);
    try {
      await action();
    } finally {
      inFlight.current = false;
      setSubmitting(false);
    }
  };
  return { submitting, submit };
};
