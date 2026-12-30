//! ATmega328P Data-Space Register Addresses (Microchip ATmega328P Datasheet §36).

pub const RAM_START: usize = 0x0100;
pub const RAM_END: u16 = 0x08FF;
pub const DATA_SPACE_SIZE: usize = 0x0900;

// GPIO (Ports B, C, D)
pub const PINB: usize = 0x23;
pub const DDRB: usize = 0x24;
pub const PORTB: usize = 0x25;

pub const PINC: usize = 0x26;
pub const DDRC: usize = 0x27;
pub const PORTC: usize = 0x28;

pub const PIND: usize = 0x29;
pub const DDRD: usize = 0x2A;
pub const PORTD: usize = 0x2B;

// External & Pin-Change Interrupts
pub const PCIFR: usize = 0x3B;
pub const EIFR: usize = 0x3C;
pub const EIMSK: usize = 0x3D;
pub const PCICR: usize = 0x68;
pub const EICRA: usize = 0x69;
pub const PCMSK0: usize = 0x6B;
pub const PCMSK1: usize = 0x6C;
pub const PCMSK2: usize = 0x6D;

// Timer Interrupt Flags
pub const TIFR0: usize = 0x35;
pub const TIFR1: usize = 0x36;
pub const TIFR2: usize = 0x37;

// EEPROM (1 KB Internal)
pub const EECR: usize = 0x3F;
pub const EEDR: usize = 0x40;
pub const EEARL: usize = 0x41;
pub const EEARH: usize = 0x42;

// Timer0
pub const TCCR0A: usize = 0x44;
pub const TCCR0B: usize = 0x45;
pub const TCNT0: usize = 0x46;
pub const OCR0A: usize = 0x47;
pub const OCR0B: usize = 0x48;
pub const TIMSK0: usize = 0x6E;

// SPI
pub const SPCR: usize = 0x4C;
pub const SPSR: usize = 0x4D;
pub const SPDR: usize = 0x4E;

// MCU Control / Stack / Status
pub const MCUSR: usize = 0x54;
pub const MCUCR: usize = 0x55;
pub const SPL: usize = 0x5D;
pub const SPH: usize = 0x5E;
pub const SREG: usize = 0x5F;

// Watchdog Timer
pub const WDTCSR: usize = 0x60;

// Timer1 (16-bit)
pub const TIMSK1: usize = 0x6F;
pub const TCCR1A: usize = 0x80;
pub const TCCR1B: usize = 0x81;
pub const TCNT1L: usize = 0x84;
pub const TCNT1H: usize = 0x85;
pub const ICR1L: usize = 0x86;
pub const ICR1H: usize = 0x87;
pub const OCR1AL: usize = 0x88;
pub const OCR1AH: usize = 0x89;
pub const OCR1BL: usize = 0x8A;
pub const OCR1BH: usize = 0x8B;

// 10-bit SAR ADC
pub const ADCL: usize = 0x78;
pub const ADCH: usize = 0x79;
pub const ADCSRA: usize = 0x7A;
pub const ADCSRB: usize = 0x7B;
pub const ADMUX: usize = 0x7C;

// Timer2
pub const TIMSK2: usize = 0x70;
pub const TCCR2A: usize = 0xB0;
pub const TCCR2B: usize = 0xB1;
pub const TCNT2: usize = 0xB2;
pub const OCR2A: usize = 0xB3;
pub const OCR2B: usize = 0xB4;

// TWI (I2C)
pub const TWBR: usize = 0xB8;
pub const TWSR: usize = 0xB9;
pub const TWAR: usize = 0xBA;
pub const TWDR: usize = 0xBB;
pub const TWCR: usize = 0xBC;

// USART0
pub const UCSR0A: usize = 0xC0;
pub const UCSR0B: usize = 0xC1;
pub const UCSR0C: usize = 0xC2;
pub const UBRR0L: usize = 0xC4;
pub const UBRR0H: usize = 0xC5;
pub const UDR0: usize = 0xC6;

// SREG bit indices
pub const SREG_C: u8 = 0;
pub const SREG_Z: u8 = 1;
pub const SREG_N: u8 = 2;
pub const SREG_V: u8 = 3;
pub const SREG_S: u8 = 4;
pub const SREG_H: u8 = 5;
pub const SREG_T: u8 = 6;
pub const SREG_I: u8 = 7;

// MCUSR bits
pub const MCUSR_PORF: u8 = 1 << 0;
pub const MCUSR_EXTRF: u8 = 1 << 1;
pub const MCUSR_BORF: u8 = 1 << 2;
pub const MCUSR_WDRF: u8 = 1 << 3;

// ATmega328P Interrupt Vector Word Addresses
pub const VEC_INT0: u16 = 0x0002;
pub const VEC_INT1: u16 = 0x0004;
pub const VEC_PCINT0: u16 = 0x0006;
pub const VEC_PCINT1: u16 = 0x0008;
pub const VEC_PCINT2: u16 = 0x000A;
pub const VEC_WDT: u16 = 0x000C;
pub const VEC_TIMER2_COMPA: u16 = 0x000E;
pub const VEC_TIMER2_COMPB: u16 = 0x0010;
pub const VEC_TIMER2_OVF: u16 = 0x0012;
pub const VEC_TIMER1_CAPT: u16 = 0x0014;
pub const VEC_TIMER1_COMPA: u16 = 0x0016;
pub const VEC_TIMER1_COMPB: u16 = 0x0018;
pub const VEC_TIMER1_OVF: u16 = 0x001A;
pub const VEC_TIMER0_COMPA: u16 = 0x001C;
pub const VEC_TIMER0_COMPB: u16 = 0x001E;
pub const VEC_TIMER0_OVF: u16 = 0x0020;
pub const VEC_USART_RX: u16 = 0x0024;
pub const VEC_SPI_STC: u16 = 0x0022;
pub const VEC_ADC: u16 = 0x002A;
pub const VEC_EE_READY: u16 = 0x002C;
pub const VEC_TWI: u16 = 0x0030;
