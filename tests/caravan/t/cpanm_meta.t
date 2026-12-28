# caravan: a lib install's install.json records the dist's name and the packages it provides,
# with their files and versions, from META or from scanning the dist's .pm files. From
# cpanminus's xt/meta.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::LibDir;
use version;

my $app = cli();
my $lib = $app->dir->child("lib");

{
    $app->run("lib", "install", "-L", "lib", "dist:MIYAGAWA/Hash-MultiValue-0.10.tar.gz");
    is $app->exit_code, 0 or diag $app->stderr;
    my $data = installed($lib)->{"Hash-MultiValue-0.10"};
    is $data->{name}, "Hash::MultiValue";
    is_deeply $data->{provides}{"Hash::MultiValue"}, { file => "lib/Hash/MultiValue.pm", version => "0.10" };
}

{
    # a module generated from a .PL file
    $app->run("lib", "install", "-L", "lib", "https://backpan.perl.org/authors/id/M/ML/MLEHMANN/common-sense-3.73.tar.gz");
    is $app->exit_code, 0 or diag $app->stderr;
    my $data = installed($lib)->{"common-sense-3.73"};
    is $data->{name}, "common::sense";
    is_deeply $data->{provides}{"common::sense"}, { file => "sense.pm.PL", version => "3.73" };
}

{
    # no_index'd directories (xt/) aren't provided
    $app->run("lib", "install", "-L", "lib", 'Module::CPANfile@0.9035');
    is $app->exit_code, 0 or diag $app->stderr;
    my $data = installed($lib)->{"Module-CPANfile-0.9035"};
    ok exists $data->{provides}{"Module::CPANfile"};
    ok !exists $data->{provides}{"xt::Utils"};
}

my @modules = (
    'Algorithm::Diff', '1.1902',
    'Test::Object', '0.07',
    'IO::String', '1.08',
    'Class::Accessor::Chained', '0.01',
    'Readonly', '1.03',
    'CPAN::Test::Dummy::Perl5::VersionDeclare', 'v0.0.1',
    'CPAN::Test::Dummy::Perl5::VersionQV', 'v0.1.0',
    'Scrabble::Dict', '0.01',
);

while (@modules) {
    my($module, $version) = splice @modules, 0, 2;
    (my $dist = $module) =~ s/::/-/g;
    $app->run("lib", "install", "-L", "lib", "$module\@$version");
    is $app->exit_code, 0, "$module\@$version" or diag $app->stderr;
    my $data = installed($lib)->{"$dist-$version"};
    ok exists $data->{provides}{$module}, "$dist-$version provides $module";
    my $want_ver = $version =~ /^v/ ? version->new($version)->numify : $version;
    is $data->{provides}{$module}{version}, $want_ver, "$module $want_ver";
}

done_testing;
