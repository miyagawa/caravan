# Ported from Carton xt/cli/mirror.t
use strict;
use Test::More;
use Bead::Test::CLI 'carton';

my $cwd = Path::Tiny->cwd;

{
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Hash::MultiValue';
EOF

    local $ENV{PERL_CARTON_MIRROR} = "$cwd/xt/mirror";
    $app->run("install");

    $app->run("list");
    like $app->stdout, qr/^Hash-MultiValue-0.08/m;
}

{
    # fallback to CPAN
    my $app = cli();
    $app->write_cpanfile(<<EOF);
requires 'PSGI';
EOF

    local $ENV{PERL_CARTON_MIRROR} = "$cwd/xt/mirror";
    $app->run("install");

    $app->run("list");
    like $app->stdout, qr/^PSGI-/m;
}

{
    # the mirror's release doesn't fit: Carton passes cpanm --cascade-search, so CPAN's
    # newer one is found
    my $app = cli();
    $app->write_cpanfile(<<EOF);
requires 'Hash::MultiValue', '0.10';
EOF

    local $ENV{PERL_CARTON_MIRROR} = "$cwd/xt/mirror";
    $app->run("install");
    is $app->exit_code, 0 or diag $app->stderr;

    $app->run("list");
    like $app->stdout, qr/^Hash-MultiValue-0\.(?!08)\d+/m;
}

done_testing;



