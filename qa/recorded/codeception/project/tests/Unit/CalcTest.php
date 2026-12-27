<?php

namespace Tests\Unit;

use Codeception\Test\Unit;

class CalcTest extends Unit
{
    public function testAdds(): void
    {
        echo "printed by testAdds\n";
        $this->assertSame(4, 2 + 2);
    }

    public function testBroken(): void
    {
        $this->assertSame(5, 2 + 2, 'sum is wrong');
    }

    public function testThrows(): void
    {
        throw new \RuntimeException('boom');
    }

    public function testSkipped(): void
    {
        $this->markTestSkipped('not now');
    }

    public function testIncomplete(): void
    {
        $this->markTestIncomplete('later');
    }

    public function testWarns(): void
    {
        trigger_error('careful', E_USER_WARNING);
        $this->assertTrue(true);
    }

    /** @dataProvider sums */
    public function testSums(int $a): void
    {
        $this->assertSame(1, $a);
    }

    public static function sums(): array
    {
        return [[1], 'big "one" #2 @x/y' => [9], 'zażółć a^b' => [1]];
    }
}
