// Decodes JPEG frames off the main thread; the bitmap is transferred back.
self.onmessage = async (e: MessageEvent<{ id: number; data: ArrayBuffer }>) => {
  const { id, data } = e.data;
  try {
    const bitmap = await createImageBitmap(new Blob([data], { type: 'image/jpeg' }));
    (self as unknown as Worker).postMessage({ id, bitmap }, [bitmap]);
  } catch {
    (self as unknown as Worker).postMessage({ id, bitmap: null });
  }
};
