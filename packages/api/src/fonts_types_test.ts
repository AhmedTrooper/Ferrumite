import { load } from './fonts';

load('Inter', 'fonts/Inter.woff2', { weight: 600, display: 'swap' });
load('Brand Serif', 'fonts/brand.ttf', { style: 'italic' });

// @ts-expect-error Only Servo-supported bundle font formats are accepted.
load('Legacy', 'fonts/legacy.woff');

// @ts-expect-error Font display values follow the CSS Font Loading specification.
load('Inter', 'fonts/Inter.woff2', { display: 'immediate' });
