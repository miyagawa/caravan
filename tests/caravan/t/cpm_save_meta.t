# caravan: a lib's .meta/DIST has the dist's MYMETA.json and install.json, for MakeMaker,
# Module::Build and static installs, built or reused. From cpm's t/38_save_meta.t.
use strict;
use Test::More;
use Config;
use JSON::PP;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;

sub read_json_file {
    my $path = shift;
    open my $fh, "<", $path or die "$!: $path";
    JSON::PP::decode_json join "", <$fh>;
}

my $app = cli(own_home => 1);
for my $times (1..2) { # 1 builds, 2 reuses the builds (into a new lib, as cpm's harness)
    my $local = $app->dir->child("lib$times");
    $app->run("lib", "install", "-L", "lib$times",
        "common::sense\@3.75", # ExtUtils::MakeMaker
        "CPAN::Test::Dummy::Perl5::ModuleBuild\@0.001", # Module::Build
        "Darwin::InitObjC\@0.001", # static install
    );
    is $app->exit_code, 0 or diag $app->stderr;

    if ($times == 1) {
        unlike $app->build_log, qr/^Using prebuilt /m;
    } elsif ($times == 2) {
        like $app->build_log, qr/^Using prebuilt /m;
    }

    my ($file, $json);

    $file = "$local/lib/perl5/$Config{archname}/.meta/Darwin-InitObjC-0.001/MYMETA.json";
    $json = read_json_file $file;
    is $json->{name}, "Darwin-InitObjC";
    $file = "$local/lib/perl5/$Config{archname}/.meta/Darwin-InitObjC-0.001/install.json";
    $json = read_json_file $file;
    is $json->{provides}{"Darwin::InitObjC"}{version}, "0.001";

    $file = "$local/lib/perl5/$Config{archname}/.meta/common-sense-3.75/MYMETA.json";
    $json = read_json_file $file;
    is $json->{name}, "common-sense";
    $file = "$local/lib/perl5/$Config{archname}/.meta/common-sense-3.75/install.json";
    $json = read_json_file $file;
    is $json->{provides}{"common::sense"}{version}, "3.75";

    $file = "$local/lib/perl5/$Config{archname}/.meta/CPAN-Test-Dummy-Perl5-ModuleBuild-0.001/MYMETA.json";
    $json = read_json_file $file;
    is $json->{name}, "CPAN-Test-Dummy-Perl5-ModuleBuild";
    $file = "$local/lib/perl5/$Config{archname}/.meta/CPAN-Test-Dummy-Perl5-ModuleBuild-0.001/install.json";
    $json = read_json_file $file;
    is $json->{provides}{"CPAN::Test::Dummy::Perl5::ModuleBuild"}{version}, "0.001";
}

done_testing;
