<?php
use PHPUnit\Framework\TestCase;
interface Foo { public function a(): int; }
final class ShapeTest extends TestCase {
  public function testExpect(): void { $this->expectException(RuntimeException::class); }
  public function testMock(): void { $m = $this->createMock(Foo::class); $m->expects($this->once())->method('a')->willReturn(1); }
  public function testDiff(): void { self::assertEquals(['a' => 1, 'b' => "x\ny"], ['a' => 2, 'b' => "x\nz"]); }
  public function testBin(): void { self::fail("bad \xff\x00\x1b[31m bytes ]]> <&"); }
  public function testNested(): void { throw new LogicException('outer', 0, new RuntimeException('inner')); }
  public function testEcho(): void { echo 'no newline'; self::assertTrue(true); }
  public function testStderr(): void { fwrite(STDERR, "to stderr\n"); fwrite(STDOUT, "to stdout\n"); self::assertTrue(true); }
  /** @depends testExpect */
  #[PHPUnit\Framework\Attributes\Depends('testExpect')]
  public function testDepends(): void { self::assertTrue(true); }
}
