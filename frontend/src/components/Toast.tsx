import { useEffect } from 'react'
import './Toast.css'

interface Props {
  message: string | null
  onDismiss: () => void
}

export default function Toast({ message, onDismiss }: Props) {
  useEffect(() => {
    if (!message) return
    const id = setTimeout(onDismiss, 2500)
    return () => clearTimeout(id)
  }, [message, onDismiss])

  if (!message) return null

  return (
    <div className="toast" role="status" aria-live="polite">
      {message}
    </div>
  )
}
