<?php

namespace Tests\Unit;

use PHPUnit\Framework\TestCase;

final class PlainTest extends TestCase
{
    public function testPlain(): void
    {
        $this->assertTrue(true);
    }

    /** @dataProvider words */
    public function testWords(string $a): void
    {
        $this->assertSame('a', $a);
    }

    public static function words(): array
    {
        return ['first' => ['a'], 'second' => ['b']];
    }
}
