import { ref, readonly } from 'vue'

const TOKEN_KEY = 'tailr-token'
const showTokenDialog = ref(false)
const token = ref(localStorage.getItem(TOKEN_KEY) || '')
const oidcEnabled = ref(false)
const oidcUser = ref<{ username: string; name: string; email: string; groups: string[] } | null>(null)
const authReady = ref(false)
/** Multi-host syslog collector UI (Host/IP jump). From server config. */
const collectorMode = ref(false)

export type AuthStatus = {
  oidc: boolean
  authenticated: boolean
  user?: { username: string; name: string; email: string; groups: string[] }
  login_url: string
  logout_url: string
  collector_mode?: boolean
}

export function useAuth() {
  function getToken(): string {
    return token.value
  }

  function saveToken(newToken: string): void {
    token.value = newToken
    if (newToken) {
      localStorage.setItem(TOKEN_KEY, newToken)
    } else {
      localStorage.removeItem(TOKEN_KEY)
    }
    showTokenDialog.value = false
  }

  function handleAuthError(): void {
    if (oidcEnabled.value) {
      window.location.href = '/auth/login'
      return
    }
    showTokenDialog.value = true
  }

  async function refreshAuthStatus(): Promise<AuthStatus | null> {
    try {
      const res = await fetch('/api/auth/status', { credentials: 'same-origin' })
      if (!res.ok) {
        authReady.value = true
        return null
      }
      const data = (await res.json()) as AuthStatus
      oidcEnabled.value = !!data.oidc
      collectorMode.value = !!data.collector_mode
      if (data.oidc && data.authenticated && data.user) {
        oidcUser.value = data.user
      } else if (data.oidc) {
        oidcUser.value = null
      }
      authReady.value = true
      return data
    } catch {
      authReady.value = true
      return null
    }
  }

  /** On boot: if OIDC is on and we have no session, bounce to IdP login. */
  async function ensureOidcSession(): Promise<boolean> {
    const status = await refreshAuthStatus()
    if (!status?.oidc) return true
    if (status.authenticated) return true
    window.location.href = status.login_url || '/auth/login'
    return false
  }

  function logout(): void {
    window.location.href = '/auth/logout'
  }

  return {
    token: readonly(token),
    showTokenDialog: readonly(showTokenDialog),
    oidcEnabled: readonly(oidcEnabled),
    oidcUser: readonly(oidcUser),
    authReady: readonly(authReady),
    collectorMode: readonly(collectorMode),
    getToken,
    saveToken,
    handleAuthError,
    refreshAuthStatus,
    ensureOidcSession,
    logout,
  }
}
