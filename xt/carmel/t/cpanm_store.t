# bead: `bead cpanm -nL DIR Foo` builds through bead's store, shared with bead install and
# bead cpm, and installs into DIR what cpanm would have: the targets, their runtime deps,
# and the build's own deps (configure deps unless the dist installs statically). A second
# lib reuses the builds. Other shapes (tests on, --reinstall, local dirs) keep cpanm's own
# install, and BEAD_DISABLE=cpanm-store turns it off.
use strict;
use Test::More;
use Bead::XT;
use Bead::XT::CLI 'carmel';

plan skip_all => "bead only" unless Bead::XT::is_bead();
my $bead = Bead::XT::bead_bin();
my $app = cli(clean => 1);

sub files {
    my $dir = $app->dir->child(shift);
    my @f;
    $dir->visit(sub { my $p = shift; push @f, $p->relative($dir) . "" if $p->is_file && $p !~ m{/\.meta/|\.packlist$|perllocal\.pod$} }, { recurse => 1 });
    join "\n", sort @f;
}

$app->cmd($bead, "cpanm", "-nL", "s1", "Plack");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout . $app->stderr, qr/^Successfully installed Plack-[\d.]+$/m, "reports as cpanm";
like $app->stderr, qr/^\d+ distributions installed$/m;
ok $app->dir->child("s1/lib/perl5/Plack.pm")->exists;
ok $app->dir->child("s1/lib/perl5/Module/Build.pm")->exists, "a dep's configure deps (Build.PL) are installed, as cpanm does";
ok glob($app->dir->child("s1/lib/perl5/*/.meta")->stringify), "with install metadata";

$app->cmd($bead, "cpanm", "-nL", "s2", "Plack");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout . $app->stderr, qr/^Successfully installed Plack-[\d.]+ \(prebuilt\)$/m, "a second lib reuses the store's builds";
is files("s2"), files("s1"), "... and gets the same files";

$app->cmd($bead, "cpanm", "-nL", "s2", "Plack");
like $app->stdout . $app->stderr, qr/Plack is up to date/, "what's in DIR already counts, as in cpanm";

local $ENV{BEAD_DISABLE} = "cpanm-store";
$app->cmd($bead, "cpanm", "-nL", "c1", "Plack");
is $app->exit_code, 0 or diag $app->stderr;
unlike $app->stdout . $app->stderr, qr/\(prebuilt\)/, "BEAD_DISABLE=cpanm-store: cpanm's own install";
is files("c1"), files("s1"), "... which installs the same files";
delete $ENV{BEAD_DISABLE};

$app->cmd($bead, "cpanm", "-nL", "c2", "--reinstall", "Try::Tiny");
unlike $app->stdout . $app->stderr, qr/\(prebuilt\)/, "--reinstall keeps cpanm's own install";

$app->cmd($bead, "cpm", "install", "-L", "p1", "Plack");
is $app->exit_code, 0 or diag $app->stderr;
like $app->stdout . $app->stderr, qr/Using prebuilt Plack-/, "bead cpm reuses the builds bead cpanm made";

done_testing;
