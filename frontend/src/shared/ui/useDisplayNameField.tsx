import { useId, useRef, useState } from 'react';

export function useDisplayNameField(kind: 'client' | 'profile') {
  const ref = useRef<HTMLInputElement>(null);
  const errorId = useId();
  const [error, setError] = useState<string | null>(null);
  const clear = () => setError(null);

  function read(data: FormData) {
    const name = String(data.get('displayName') ?? '').trim();
    if (!name) {
      setError(`Enter a ${kind} name. Spaces alone are not a name.`);
    } else if (kind === 'client' && new TextEncoder().encode(name).byteLength > 200) {
      setError('Client name is too long. Shorten it to 200 UTF-8 bytes or fewer.');
    } else {
      clear();
      return name;
    }
    ref.current?.focus();
    return null;
  }

  return {
    input: {
      ref, name: 'displayName', required: true, maxLength: kind === 'client' ? 200 : 80,
      'aria-invalid': Boolean(error), 'aria-describedby': error ? errorId : undefined,
      onChange: clear,
    },
    feedback: error && <p id={errorId} role="alert">{error}</p>,
    read, clear,
  };
}
