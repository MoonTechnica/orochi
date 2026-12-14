import React, { createContext, useContext, useEffect, useMemo, useState } from 'react';
import { Appearance as SystemAppearance, Platform, useColorScheme } from 'react-native';
import * as Localization from 'expo-localization';
import { detectLang, t as translate, type Lang } from '@orochi/core';
import { getSecret, setSecret } from '../lib/storage';
import { codePalette, palette, type CodeColors, type Colors } from '../ui/theme';

export type Appearance = 'system' | 'light' | 'dark';

interface Prefs {
  lang: Lang;
  setLang(lang: Lang): void;
  /** Light, dark, or whatever the phone is set to. */
  appearance: Appearance;
  setAppearance(appearance: Appearance): void;
  colors: Colors;
  syntax: CodeColors;
  dark: boolean;
  t(key: string): string;
}

const Ctx = createContext<Prefs | null>(null);

/** The system's own pieces (keyboard, alerts, pickers) follow the choice too. */
function applyToSystem(appearance: Appearance) {
  if (Platform.OS === 'web') return;
  try {
    SystemAppearance.setColorScheme(appearance === 'system' ? 'unspecified' : appearance);
  } catch {
    /* an older runtime keeps following the system */
  }
}

export function PrefsProvider({ children }: { children: React.ReactNode }) {
  const scheme = useColorScheme();
  const system =
    Platform.OS === 'web' ? 'en' : (Localization.getLocales()[0]?.languageCode ?? 'en');
  const [lang, setLangState] = useState<Lang>(detectLang(system));
  const [appearance, setAppearanceState] = useState<Appearance>('system');
  useEffect(() => {
    getSecret('orochi.lang').then((saved) => {
      if (saved === 'en' || saved === 'ja') setLangState(saved);
    });
    getSecret('orochi.appearance').then((saved) => {
      if (saved !== 'light' && saved !== 'dark') return;
      setAppearanceState(saved);
      applyToSystem(saved);
    });
  }, []);
  const dark = appearance === 'system' ? scheme === 'dark' : appearance === 'dark';
  const value = useMemo<Prefs>(
    () => ({
      lang,
      setLang(next) {
        setLangState(next);
        setSecret('orochi.lang', next);
      },
      appearance,
      setAppearance(next) {
        setAppearanceState(next);
        applyToSystem(next);
        setSecret('orochi.appearance', next === 'system' ? null : next);
      },
      dark,
      colors: dark ? palette.dark : palette.light,
      syntax: dark ? codePalette.dark : codePalette.light,
      t: (key) => translate(key, lang),
    }),
    [lang, appearance, dark],
  );
  return <Ctx.Provider value={value}>{children}</Ctx.Provider>;
}

export function usePrefs(): Prefs {
  const value = useContext(Ctx);
  if (!value) throw new Error('PrefsProvider missing');
  return value;
}
