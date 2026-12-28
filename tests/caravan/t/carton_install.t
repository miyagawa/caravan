# caravan: `caravan install` of a dist with a version-range dependency (shown by `caravan tree`), of
# an ancient dist with no META (shown by `caravan list`), and of dists versioned with
# version->declare and qv(), which `caravan install --frozen` then takes from the snapshot.
# Ported from Carton xt/cli/install.t (`carton check` is `caravan install --frozen`).
use strict;
use Test::More;
use version;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'a version range' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'CPAN::Test::Dummy::Perl5::Deps::VersionRange';\n");
    $app->run_ok("install");
    ok $app->snapshot->find('Try::Tiny'), "its dependency Try::Tiny is in the snapshot";
    $app->run_ok("tree");
    like $app->stdout, qr/^ Try::Tiny \([\d.]+\)$/m, "tree shows it under the dist";
    unlike $app->stderr, qr/Could not parse snapshot file/;
};

subtest 'meta info for ancient modules' => sub {
    my $app = cli();
    $app->write_cpanfile("requires 'Algorithm::Diff';\n");
    $app->run_ok("install");
    $app->run_ok("list");
    like $app->stdout, qr/^Algorithm::Diff \([\d.]+\)$/m;
    like $app->snapshot->find('Algorithm::Diff')->name, qr/^Algorithm-Diff-[\d.]+$/, "Algorithm-Diff is in the snapshot";
};

for my $case (['version->declare', 'VersionDeclare', 'v0.0.1'], ['qv()', 'VersionQV', 'v0.1.0']) {
    my($what, $name, $version) = @$case;
    subtest "meta info for modules with $what" => sub {
        my $module = "CPAN::Test::Dummy::Perl5::$name";
        my $app = cli();
        $app->write_cpanfile("requires '$module', '$version';\n");
        $app->run_ok("install");
        (my $dist = $module) =~ s/::/-/g;
        my $entry = $app->snapshot->find($module);
        is $entry->name, "$dist-$version", "the snapshot has $dist-$version";
        # the snapshot writes the version numified, as 02packages does
        ok(version->parse($entry->version_for($module)) == version->parse($version), "... providing $module $version");
        $app->run_ok("install", "--frozen");
        unlike $app->stderr, qr/is not installed|doesn't have/, "--frozen finds it satisfied";
        $app->run_ok("exec", "perl", "-M$module", "-e", "print $module->VERSION");
        is $app->stdout, $version, "exec loads $module $version";
    };
}

done_testing;
