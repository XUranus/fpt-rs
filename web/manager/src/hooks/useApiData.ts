import { useEffect, useState } from 'react'
import { errorMessage } from '../utils'

export function useApiData<T>(load: () => Promise<T>, deps: unknown[] = []) {
  const [data, setData] = useState<T | null>(null)
  const [loading, setLoading] = useState(true)
  const [error, setError] = useState<string | null>(null)
  const [version, setVersion] = useState(0)

  useEffect(() => {
    let cancelled = false
    setLoading(true)
    setError(null)
    load()
      .then((value) => {
        if (!cancelled) setData(value)
      })
      .catch((err) => {
        if (!cancelled) setError(errorMessage(err))
      })
      .finally(() => {
        if (!cancelled) setLoading(false)
      })
    return () => {
      cancelled = true
    }
    // The caller controls reload keys through deps.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [version, ...deps])

  return {
    data,
    loading,
    error,
    reload: () => setVersion((value) => value + 1),
  }
}
