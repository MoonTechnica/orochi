import React from 'react';
import { Image } from 'react-native';

export const BRAIN = 'Orochi Brain';
export const brainSpeakerPortrait = require('../../assets/orochi-brain-speaker.png');

export function isBrain(name: string | null | undefined): boolean {
  return name === 'assistant' || name === 'orochi-brain';
}

export function BrainPortrait({ size }: { size: number }) {
  return (
    <Image
      source={require('../../assets/orochi-brain-team.png')}
      style={{ width: size, height: size }}
      resizeMode="contain"
      accessible={false}
    />
  );
}
