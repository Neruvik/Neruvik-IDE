<?php
use PHPUnit\Framework\TestCase;
final class BadSetTest extends TestCase {
  public function testGood(): void { self::assertTrue(true); }
  /** @dataProvider sets */
  #[PHPUnit\Framework\Attributes\DataProvider('sets')]
  public function testBad(int $a): void { self::assertTrue(true); }
  public static function sets(): array { throw new RuntimeException('provider broke'); }
}
