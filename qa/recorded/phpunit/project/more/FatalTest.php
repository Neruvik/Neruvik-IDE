<?php
use PHPUnit\Framework\TestCase;
final class FatalTest extends TestCase {
  public function testOne(): void { self::assertTrue(true); }
  public function testFatal(): void { ini_set('memory_limit', '20M'); $a = str_repeat('x', 100000000); }
  public function testAfter(): void { self::assertTrue(true); }
}
