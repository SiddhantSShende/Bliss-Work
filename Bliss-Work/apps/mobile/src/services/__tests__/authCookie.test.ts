jest.mock('@preeternal/react-native-cookie-manager', () => ({
  __esModule: true,
  default: {
    get: jest.fn(),
    clearByName: jest.fn(),
  },
}));
jest.mock('../secureStore', () => ({
  getStoredRefreshToken: jest.fn(),
  setStoredRefreshToken: jest.fn(),
  clearStoredRefreshToken: jest.fn(),
}));

import CookieManager from '@preeternal/react-native-cookie-manager';
import {
  clearRefreshTokenEverywhere,
  getRefreshToken,
  initAuthCookie,
  persistRefreshToken,
  syncRefreshTokenFromJar,
} from '../authCookie';
import {
  clearStoredRefreshToken,
  getStoredRefreshToken,
  setStoredRefreshToken,
} from '../secureStore';

const jarGet = CookieManager.get as jest.Mock;
const jarClearByName = CookieManager.clearByName as jest.Mock;
const mirrorGet = getStoredRefreshToken as jest.Mock;
const mirrorSet = setStoredRefreshToken as jest.Mock;
const mirrorClear = clearStoredRefreshToken as jest.Mock;

const AUTH_BASE = 'https://auth.example.com/api';
const ORIGIN = 'https://auth.example.com';

beforeEach(() => {
  jest.clearAllMocks();
  initAuthCookie(AUTH_BASE);
});

describe('syncRefreshTokenFromJar (mirrors a fresh cookie after login/refresh)', () => {
  it('mirrors the jar value into the Keychain when the native jar has one', async () => {
    jarGet.mockResolvedValue({ refresh_token: { value: 'jar-token' } });

    await syncRefreshTokenFromJar();

    expect(jarGet).toHaveBeenCalledWith(ORIGIN);
    expect(mirrorSet).toHaveBeenCalledWith('jar-token');
  });

  it('leaves the existing mirror alone when the jar has no refresh cookie (HttpOnly, not set this response)', async () => {
    jarGet.mockResolvedValue({});

    await syncRefreshTokenFromJar();

    expect(mirrorSet).not.toHaveBeenCalled();
  });

  it('treats a native jar failure as "nothing to mirror" rather than throwing', async () => {
    jarGet.mockRejectedValue(new Error('native module unavailable'));

    await expect(syncRefreshTokenFromJar()).resolves.toBeUndefined();
    expect(mirrorSet).not.toHaveBeenCalled();
  });
});

describe('getRefreshToken (PlatformConfig.getRefreshToken: mirror first, jar as fallback)', () => {
  it('returns the Keychain mirror without touching the jar when present', async () => {
    mirrorGet.mockResolvedValue('mirrored-token');

    const token = await getRefreshToken();

    expect(token).toBe('mirrored-token');
    expect(jarGet).not.toHaveBeenCalled();
  });

  it('falls back to the jar and re-mirrors it when the Keychain mirror is missing', async () => {
    mirrorGet.mockResolvedValue(null);
    jarGet.mockResolvedValue({ refresh_token: { value: 'jar-fallback' } });

    const token = await getRefreshToken();

    expect(token).toBe('jar-fallback');
    expect(mirrorSet).toHaveBeenCalledWith('jar-fallback');
  });

  it('returns null when neither the mirror nor the jar has the cookie (missing/expired)', async () => {
    mirrorGet.mockResolvedValue(null);
    jarGet.mockResolvedValue({});

    const token = await getRefreshToken();

    expect(token).toBeNull();
    expect(mirrorSet).not.toHaveBeenCalled();
  });

  it('does not throw when the native jar read fails during fallback', async () => {
    mirrorGet.mockResolvedValue(null);
    jarGet.mockRejectedValue(new Error('storage_error'));

    await expect(getRefreshToken()).resolves.toBeNull();
  });
});

describe('persistRefreshToken (PlatformConfig.persistRefreshToken passthrough)', () => {
  it('mirrors a non-null token to the Keychain', async () => {
    await persistRefreshToken('fresh-token');
    expect(mirrorSet).toHaveBeenCalledWith('fresh-token');
    expect(mirrorClear).not.toHaveBeenCalled();
  });

  it('clears the Keychain mirror when given null', async () => {
    await persistRefreshToken(null);
    expect(mirrorClear).toHaveBeenCalled();
    expect(mirrorSet).not.toHaveBeenCalled();
  });
});

describe('clearRefreshTokenEverywhere (sign-out cleanup)', () => {
  it('clears both the Keychain mirror and the native jar cookie', async () => {
    jarClearByName.mockResolvedValue(true);

    await clearRefreshTokenEverywhere();

    expect(mirrorClear).toHaveBeenCalled();
    expect(jarClearByName).toHaveBeenCalledWith(ORIGIN, 'refresh_token');
  });

  it('still clears the Keychain mirror even if the native clearByName call fails', async () => {
    jarClearByName.mockRejectedValue(new Error('not_supported'));

    await expect(clearRefreshTokenEverywhere()).resolves.toBeUndefined();
    expect(mirrorClear).toHaveBeenCalled();
  });

  it('skips the native call entirely when no cookie origin was ever initialized', async () => {
    initAuthCookie('');

    await clearRefreshTokenEverywhere();

    expect(jarClearByName).not.toHaveBeenCalled();
    expect(mirrorClear).toHaveBeenCalled();
  });
});
