# caravan: with .caravan/ removed, caravan install restores the project from the snapshot, on a
# build cache of the test's own. From Carmel's t/install_restore.t (its TEST_CLEAN skip
# is cli(clean => 1)).
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'caravan install from snapshot' => sub {
    my $app = cli(clean => 1);

    for my $spec ('0', '1.007', '==1.007') {
        $app->write_cpanfile(<<EOF);
requires 'Class::Tiny', '$spec';
EOF

        $app->run_ok("install");
        my $pin = $app->snapshot->find('Class::Tiny')->name;
        like $pin, qr/^Class-Tiny-[\d.]+(?:-TRIAL)?$/, "spec '$spec': the snapshot pins $pin";
        # CPAN has 1.007 only as a developer release, which an exact == V may take (docs/DESIGN.md)
        is $pin, "Class-Tiny-1.007-TRIAL", "spec '$spec': == 1.007 pins 1.007" if $spec eq '==1.007';

        $app->dir->child(".caravan")->remove_tree({ safe => 0 });
        ok !$app->dir->child(".caravan")->exists, ".caravan/ removed";

        $app->run_ok("install");
        ok $app->dir->child(".caravan/env.json")->exists, "spec '$spec': .caravan/ restored";
        is $app->snapshot->find('Class::Tiny')->name, $pin, "spec '$spec': the snapshot still pins $pin";
        (my $want = $pin) =~ s/^Class-Tiny-|-TRIAL$//g;
        $app->run_ok("exec", "perl", "-MClass::Tiny", "-e", 'print Class::Tiny->VERSION');
        is $app->stdout, $want, "spec '$spec': exec loads Class::Tiny $want";
    }
};

done_testing;
