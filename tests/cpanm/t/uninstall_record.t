use strict;
use Test::More;
use Bead::Test::Cpanm;

# -U takes the install record (.meta/<dist>) out too, so `bead lib list` doesn't show the
# dist any more (cpanminus #415), and fails when a file can't be removed (cpanminus #262)
my $lib = "$ENV{PERL_CPANM_HOME}/perl5/lib/perl5";

run_L 'Hash::MultiValue';
my ($meta) = glob "$lib/*/.meta/Hash-MultiValue-*";
ok $meta && -d $meta, "the install record is there";
my (undef, undef, $exit) = run_L '-U', '-f', 'Hash::MultiValue';
is $exit, 0;
like last_build_log, qr/Successfully uninstalled Hash::MultiValue/;
ok !-e $meta, "and gone after -U";

SKIP: {
    skip "root can remove a read-only directory's files", 4 if $> == 0;
    run_L 'Hash::MultiValue';
    chmod 0555, "$lib/Hash" or die $!;
    my (undef, undef, $exit) = run_L '-U', '-f', 'Hash::MultiValue';
    chmod 0755, "$lib/Hash";
    isnt $exit, 0, "a file that couldn't be removed fails the uninstall";
    unlike last_build_log, qr/Successfully uninstalled/;
    ok glob("$lib/*/auto/Hash/MultiValue/.packlist"), "the .packlist stays, to uninstall again";
    (undef, undef, $exit) = run_L '-U', '-f', 'Hash::MultiValue';
    is $exit, 0, "which then works";
}

done_testing;
