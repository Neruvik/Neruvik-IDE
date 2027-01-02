<?php
use PHPUnit\Framework\TestCase;
final class SetupTest extends TestCase {
  public static function setUpBeforeClass(): void { throw new RuntimeException('no database'); }
  public function testA(): void { self::assertTrue(true); }
  public function testB(): void { self::assertTrue(true); }
}
